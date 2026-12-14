use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    args::nat_rust_argc_matches,
    exception_object::{is_return_jump, matches_jump},
    instance_variables::{allocate, SymbolTable},
    nat_rust_visit_cell, nat_rust_visit_value, RubyResult, Status, Value,
};
use core::ptr::null_mut;
use core::{
    cell::Cell,
    ffi::{c_char, c_int, c_void, CStr},
};

// A present entry without a method is an explicit undef. The visibility tag
// matches MethodVisibility in the native runtime.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct TableMethod {
    pub(crate) method: Option<MethodRef>,
    pub(crate) visibility: u32,
}

pub(crate) type MethodTable = SymbolTable<TableMethod>;

pub(crate) struct MethodCache {
    version: u64,
    table: MethodTable,
}

// A direct-mapped cache owned by one Ruby thread. The collector visits it
// while all other threads are stopped. Updates hold the GC lock so a stopped
// thread cannot leave a partially written entry.
const DISPATCH_CACHE_SIZE: usize = 128;

pub(crate) struct DispatchCache {
    version: Cell<u64>,
    slots: [Cell<Option<DispatchEntry>>; DISPATCH_CACHE_SIZE],
}

#[derive(Clone, Copy)]
struct DispatchEntry {
    scope: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    found: TableMethod,
}

impl DispatchCache {
    pub(crate) fn new() -> Self {
        Self { version: Cell::new(0), slots: [const { Cell::new(None) }; DISPATCH_CACHE_SIZE] }
    }

    fn slot(&self, scope: *mut c_void, name: crate::symbol_object::SymbolRef) -> &Cell<Option<DispatchEntry>> {
        let key = (scope as u64).rotate_left(32) ^ name.as_void() as u64;
        &self.slots[crate::value::identity_hash(key) & (DISPATCH_CACHE_SIZE - 1)]
    }

    pub(crate) fn get(&self, scope: *mut c_void, name: crate::symbol_object::SymbolRef, version: u64) -> Option<TableMethod> {
        if self.version.get() != version {
            return None;
        }
        let entry = self.slot(scope, name).get()?;
        (entry.scope.as_void() == scope && entry.name == name).then_some(entry.found)
    }

    pub(crate) fn store(
        &self,
        _lock: &crate::gc::GcLock,
        scope: crate::module_object::ModuleRef,
        name: crate::symbol_object::SymbolRef,
        version: u64,
        found: TableMethod,
    ) {
        if self.version.get() != version {
            for slot in &self.slots {
                slot.set(None);
            }
            self.version.set(version);
        }
        self.slot(scope.as_void(), name).set(Some(DispatchEntry { scope, name, found }));
    }

    /// # Safety
    /// `visitor` belongs to the collector and the cache's owner is stopped
    /// or is the collecting thread.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        for entry in self.slots.iter().filter_map(Cell::get) {
            unsafe {
                nat_rust_visit_value(visitor, entry.scope.value());
                nat_rust_visit_cell(visitor, crate::gc::cell_ptr(entry.found.method));
            }
        }
    }
}

extern "C" {
    fn free(address: *mut c_void);
}

/// The native module owns the table pointer and serializes access with the GC
/// lock. The GC owns method cells, including those referenced by copied tables.
///
/// # Safety
///
/// `table` is null or a table this module allocated that nothing uses
/// afterward.
pub(crate) unsafe fn nat_rust_method_table_drop(table: *mut MethodTable) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

/// # Safety
///
/// `source` is null or points to a live table, and the caller holds the GC
/// lock.
pub(crate) unsafe fn nat_rust_method_table_copy(source: *const MethodTable) -> *mut MethodTable {
    unsafe { source.as_ref() }.map_or(null_mut(), |source| allocate(source.clone()))
}

/// # Safety
///
/// `table` is null or points to a live table, and the caller holds the GC lock.
pub(crate) unsafe fn table_method(table: *const MethodTable, name: *mut c_void) -> Option<TableMethod> {
    let table = unsafe { table.as_ref() }?;
    table.find(name).as_ref().map(|entry| entry.value)
}

/// # Safety
///
/// `owner` points to a writable table slot that is null or holds a live table,
/// and the caller holds the GC lock.
pub(crate) unsafe fn nat_rust_method_table_set(
    owner: *mut *mut MethodTable,
    name: *mut c_void,
    method: Option<MethodRef>,
    visibility: u32,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(MethodTable::new(32))) };
    }
    let table = unsafe { &mut *owner.read() };
    store_method(table, name, method, visibility);
}

fn store_method(table: &mut MethodTable, name: *mut c_void, method: Option<MethodRef>, visibility: u32) {
    let value = TableMethod { method, visibility };
    let (entry, inserted) = table.insert(name, value);
    if !inserted {
        {
            (*entry).value = value
        };
    }
}

/// Cache access happens under the GC lock. A cache is allocated
/// on the first successful lookup, including lookup of an explicit undef.
///
/// # Safety
///
/// `cache` is null or points to a live cache, and the caller holds the GC lock.
pub(crate) unsafe fn cached_method(cache: *const MethodCache, current_version: u64, name: *mut c_void) -> Option<TableMethod> {
    let cache = unsafe { cache.as_ref() }?;
    if cache.version != current_version {
        return None;
    }
    unsafe { table_method(&cache.table, name) }
}

/// # Safety
///
/// `owner` points to a writable cache slot that is null or holds a live cache,
/// and the caller holds the GC lock.
pub(crate) unsafe fn cache_method(owner: *mut *mut MethodCache, current_version: u64, name: *mut c_void, entry: TableMethod) {
    if unsafe { owner.read() }.is_null() {
        let cache = allocate(MethodCache { version: current_version, table: MethodTable::new(32) });
        unsafe { owner.write(cache) };
    }
    let cache = unsafe { &mut *owner.read() };
    if cache.version != current_version {
        cache.table.clear();
        cache.version = current_version;
    }
    store_method(&mut cache.table, name, entry.method, entry.visibility);
}

/// # Safety
///
/// `cache` is null or a cache this module allocated that nothing uses
/// afterward.
pub(crate) unsafe fn nat_rust_method_cache_drop(cache: *mut MethodCache) {
    if !cache.is_null() {
        unsafe {
            cache.drop_in_place();
            free(cache.cast());
        }
    }
}

/// # Safety
///
/// `cache` is null or points to a live cache, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_method_cache(cache: *const MethodCache, visitor: *mut c_void) {
    let Some(cache) = (unsafe { cache.as_ref() }) else { return };
    unsafe { nat_rust_trace_method_table(&cache.table, visitor) }
}

/// # Safety
///
/// `table` is null or points to a live table, and the caller holds the GC lock.
pub(crate) unsafe fn nat_rust_method_table_remove(table: *mut MethodTable, name: *mut c_void) -> bool {
    let Some(table) = (unsafe { table.as_mut() }) else { return false };
    table.unlink(name).is_some()
}

/// # Safety
///
/// The slots and symbol must be live. The caller holds the method-table lock.
pub(crate) unsafe fn nat_rust_mutate_method_table(table: *mut *mut MethodTable, name: *mut c_void, remove: bool, visibility: u32) -> bool {
    if remove {
        let current = unsafe { table.read() };
        if !unsafe { table_method(current, name) }.is_some_and(|entry| entry.method.is_some()) {
            return false;
        }
        unsafe { nat_rust_method_table_remove(current, name) }
    } else {
        unsafe { nat_rust_method_table_set(table, name, None, visibility) };
        true
    }
}

/// # Safety
///
/// `table` is null or points to a live table, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_method_table(table: *const MethodTable, visitor: *mut c_void) {
    let Some(table) = (unsafe { table.as_ref() }) else { return };
    for entry in table.entries() {
        let (name, method) = ((*entry).name, (*entry).value.method);
        unsafe { nat_rust_visit_cell(visitor, name) };
        unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(method)) };
    }
}

// The native Method cell supplies inline storage for these GC references.
pub(crate) struct MethodReferences {
    owner: *mut c_void,
    scope: Option<crate::lexical_scope::ScopeRef>,
    env: Option<crate::env::EnvRef>,
    original: Option<MethodRef>,
    bound_self: Option<Value>,
    // An alias keeps its original definition's place for super lookup.
    alias: bool,
}

const _: () = assert!(core::mem::size_of::<MethodReferences>() <= 56);
const _: () = assert!(core::mem::align_of::<MethodReferences>() <= 8);

// Fills in a new Method's references.
fn init_method_references(method: MethodRef, owner: *mut c_void, scope: Option<crate::lexical_scope::ScopeRef>, bound_self: Option<Value>) {
    let references = MethodReferences { owner, scope, env: None, original: None, bound_self, alias: false };
    unsafe { method_references(method).write(references) };
}

/// # Safety
///
/// `references` holds initialized MethodReferences that nothing uses afterward.
pub(crate) unsafe fn nat_rust_drop_method_references(references: *mut MethodReferences) {
    unsafe { references.drop_in_place() };
}

/// # Safety
///
/// `references` points to initialized MethodReferences, and `visitor` comes
/// from the collector.
pub(crate) unsafe fn nat_rust_trace_method_references(references: *const MethodReferences, visitor: *mut c_void) {
    let references = unsafe { &*references };
    let visit = |child| unsafe { nat_rust_visit_cell(visitor, child) };
    visit(references.owner);
    visit(crate::gc::cell_ptr(references.env));
    if let Some(value) = references.bound_self {
        unsafe { nat_rust_visit_value(visitor, value) };
    }
    visit(crate::gc::cell_ptr(references.original));
    visit(crate::gc::cell_ptr(references.scope))
}

// Keep the layout in sync with Rust::CheckedExit in the native bridge.
#[repr(C)]
pub(crate) struct CheckedExit {
    pub(crate) status: Status,
    pub(crate) payload: u64,
}

// The compiler emits the ParamDescriptor layout and kind tags from method.hpp.
#[repr(C)]
pub(crate) struct ParamDescriptor {
    kind: u8,
    name: *const c_char,
}

const END: u8 = 0;
const REQUIRED: u8 = 1;
const OPTIONAL: u8 = 2;
const REST: u8 = 3;
const REQUIRED_KEYWORD: u8 = 4;
const KEYWORD: u8 = 5;
const KEYWORD_REST: u8 = 6;
const NO_KEYWORDS: u8 = 7;
const BLOCK: u8 = 8;

impl ParamDescriptor {
    pub(crate) const ANONYMOUS_REQUIRED: Self = Self { kind: REQUIRED, name: core::ptr::null() };
    pub(crate) const ANONYMOUS_REST: Self = Self { kind: REST, name: core::ptr::null() };
    pub(crate) const TERMINATOR: Self = Self { kind: END, name: core::ptr::null() };
}

#[repr(C)]
pub(crate) struct MethodArity {
    min: usize,
    max: usize,
    rest: bool,
    keywords: bool,
}

/// # Safety
///
/// The table must be live and end with an END descriptor. The mismatch slot
/// must be writable and is filled when this function returns false.
pub(crate) unsafe fn nat_rust_method_arity_matches(
    mut parameters: *const ParamDescriptor,
    positional: usize,
    total: usize,
    mismatch: &mut MethodArity,
) -> bool {
    let mut arity = MethodArity { min: 0, max: 0, rest: false, keywords: false };
    loop {
        match unsafe { (*parameters).kind } {
            END => break,
            REQUIRED => {
                // A valid table has fewer entries than usize::MAX.
                arity.min = arity.min.wrapping_add(1);
                arity.max = arity.max.wrapping_add(1);
            }
            OPTIONAL => arity.max = arity.max.wrapping_add(1),
            REST => arity.rest = true,
            REQUIRED_KEYWORD | KEYWORD | KEYWORD_REST | NO_KEYWORDS => arity.keywords = true,
            _ => {}
        }
        parameters = parameters.wrapping_add(1);
    }

    let count = if arity.keywords { positional } else { total };
    let max = if arity.rest { usize::MAX } else { arity.max };
    if nat_rust_argc_matches(count, arity.min, max) {
        return true;
    }
    {
        *mismatch = arity
    };
    false
}

pub(crate) fn nat_rust_root_method(mut method: MethodRef) -> MethodRef {
    while let Some(original) = nat_rust_original_method(method) {
        method = original;
    }
    method
}

pub(crate) fn resolve_super(lookup: &mut SuperLookup, current: MethodRef) -> RubyResult<Option<MethodRef>> {
    let original = nat_rust_root_method(current);
    let mut anchor_found = false;
    // As in MRI, super from an alias continues after the original
    // definition, and super from a copied method continues after the
    // installed copy. Both use the original method's name.
    let alias = nat_rust_method_is_alias(current);
    let (first, second) = if alias { (original, current) } else { (current, original) };
    let found = lookup_super(lookup, original, first, &mut anchor_found)?;
    // The preferred anchor can be absent from the receiver's ancestors, as
    // with a body copied onto another object. Then try the other one.
    if !anchor_found && original != current {
        return lookup_super(lookup, original, second, &mut anchor_found);
    }
    Ok(found)
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub(crate) enum MethodAccess {
    Private = 0,
    Protected,
    Undefined,
    Allowed,
}

/// # Safety
///
/// The environment, receiver class, and output slots must remain live.
/// A non-null caller points to the Ruby value sending the message.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_access(
    env: crate::env::EnvRef,
    receiver_class: *mut c_void,
    defined: bool,
    visibility: c_int,
    minimum: c_int,
    caller: *const Value,
    access: *mut MethodAccess,
    payload: &mut u64,
) -> Status {
    const PROTECTED: c_int = 1;

    let result = if !defined {
        MethodAccess::Undefined
    } else if visibility >= minimum {
        MethodAccess::Allowed
    } else if visibility == PROTECTED {
        let mut allowed = false;
        if !caller.is_null() {
            let status = unsafe { nat_rust_protected_caller(env, caller.read(), receiver_class, &mut allowed, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        if allowed {
            MethodAccess::Allowed
        } else {
            MethodAccess::Protected
        }
    } else {
        MethodAccess::Private
    };
    unsafe { access.write(result) };
    Status::Ok
}

/// # Safety
///
/// A non-null table must contain valid descriptors ending in END. Non-null
/// names are live C strings. The result array and output slots must be live.
pub(crate) unsafe fn nat_rust_method_parameters(
    mut parameters: *const ParamDescriptor,
    arity: c_int,
    as_proc: bool,
    array: *mut c_void,
) -> crate::RubyResult<u64> {
    let required = if as_proc { c"opt" } else { c"req" };
    let push = |kind: &CStr, name: *const c_char| unsafe { nat_rust_push_parameter(array, kind.as_ptr(), name) };

    // Fixed-arity native methods have no names. Variadic native methods
    // reflect as one anonymous rest parameter.
    if parameters.is_null() {
        if arity < 0 {
            return push(c"rest", core::ptr::null());
        }
        for _ in 0..arity {
            push(required, core::ptr::null())?;
        }
        return Ok(0);
    }

    loop {
        let descriptor = unsafe { &*parameters };
        let kind = match descriptor.kind {
            END => return Ok(0),
            REQUIRED => required,
            OPTIONAL => c"opt",
            REST => c"rest",
            REQUIRED_KEYWORD => c"keyreq",
            KEYWORD => c"key",
            KEYWORD_REST => c"keyrest",
            NO_KEYWORDS => c"nokey",
            BLOCK => c"block",
            _ => {
                parameters = parameters.wrapping_add(1);
                continue;
            }
        };
        push(kind, descriptor.name)?;
        parameters = parameters.wrapping_add(1);
    }
}

/// # Safety
///
/// The environment, payload, and native exception slot must be live. A Ruby
/// exit carries a live exception or throw pointer. A non-null checked exit
/// slot must be writable and distinct from the payload.
pub(crate) unsafe fn nat_rust_finish_method(
    env: crate::env::EnvRef,
    return_point: i64,
    status: Status,
    payload: &mut u64,
    exit: *mut CheckedExit,
) -> Status {
    if matches!(status, Status::RubyException) {
        let exception = *payload;
        // Block-backed methods can accept a return without a specific token.
        let matches_return =
            if return_point == -1 { is_return_jump(exception) } else { return_point > 0 && matches_jump(exception, return_point) };
        if matches_return {
            return nat_rust_method_exit_value(env, exception, payload);
        }
    }

    forward_checked_exit(status, payload, unsafe { exit.as_mut() })
}

/// Moves a Ruby exception or throw from `payload` into `exit`, if given.
pub(crate) fn forward_checked_exit(status: Status, payload: &mut u64, exit: Option<&mut CheckedExit>) -> Status {
    if let Some(exit) = exit.filter(|_| matches!(status, Status::RubyException | Status::RubyThrow)) {
        *exit = CheckedExit { status, payload: *payload };
        *payload = Value::NIL.to_bits();
        return Status::Ok;
    }
    status
}

/// The payload of a Method cell.
#[repr(C)]
pub(crate) struct MethodData {
    name: crate::string_buffer::StringBuffer,
    references: [u64; 7],
    function: *const c_void,
    checked_function: Option<CheckedMethodFn>,
    arity: core::ffi::c_int,
    break_point: core::ffi::c_int,
    // Null bytes means the method has no source file.
    file: crate::string_buffer::StringBuffer,
    line: usize,
    has_line: bool,
    ruby2_keywords: core::sync::atomic::AtomicBool,
    parameters: *const c_void,
}

const METHOD_KIND: u8 = 10;

/// The method's checked entry, which identifies its implementation.
pub(crate) fn method_entry(method: MethodRef) -> *const c_void {
    unsafe { (*method_data(method)).checked_function }.map_or(core::ptr::null(), |function| function as *const c_void)
}

pub(crate) fn native_function(method: MethodRef) -> *const c_void {
    unsafe { (*method_data(method)).function }
}

pub(crate) fn method_arity(method: MethodRef) -> c_int {
    unsafe { (*method_data(method)).arity }
}
#[repr(C)]
pub(crate) struct MethodCell {
    header: crate::gc::CellHeader,
    data: MethodData,
}

unsafe impl crate::gc::CellType for MethodCell {
    const KIND: u8 = METHOD_KIND;
}

pub(crate) type MethodRef = crate::gc::CellRef<MethodCell>;

const _: () = assert!(core::mem::offset_of!(MethodCell, data) == 8);
const METHOD_SIZE: usize = core::mem::size_of::<MethodCell>();

/// An empty Method cell for a constructor to fill in.
fn allocate_method() -> MethodRef {
    let cell = crate::gc::nat_rust_heap_allocate(METHOD_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    let empty = crate::string_buffer::StringBuffer::new;
    unsafe {
        cell.write(<MethodCell as crate::gc::CellType>::KIND);
        core::ptr::addr_of_mut!((*cell.cast::<MethodCell>()).data).write(MethodData {
            name: empty(),
            references: [0; 7],
            function: core::ptr::null(),
            checked_function: None,
            arity: 0,
            break_point: 0,
            file: empty(),
            line: 0,
            has_line: false,
            ruby2_keywords: core::sync::atomic::AtomicBool::new(false),
            parameters: core::ptr::null(),
        });
    }
    unsafe { MethodRef::new_unchecked(cell.cast()) }
}

/// Frees a Method's name and file. C++ drops the references separately.
///
/// # Safety
///
/// `data` must be a Method's payload, not used again afterwards.
pub(crate) unsafe fn nat_rust_drop_method_strings(data: *mut MethodData) {
    unsafe {
        (*data).name.release();
        (*data).file.release();
    }
}

const _: () = assert!(core::mem::size_of::<MethodReferences>() <= core::mem::size_of::<[u64; 7]>());
// Keep Method cells in the 256-byte GC size class.
const _: () = assert!(METHOD_SIZE <= 256);

// A protected method is callable from a self of the receiver's class.
fn nat_rust_protected_caller(
    _env: crate::env::EnvRef,
    caller: Value,
    receiver_class: *mut c_void,
    allowed: &mut bool,
    _payload: &mut u64,
) -> Status {
    *allowed = crate::object::value_is_a(caller, Value::from_bits(receiver_class as u64));
    Status::Ok
}

fn method_data(method: MethodRef) -> *mut MethodData {
    unsafe { core::ptr::addr_of_mut!((*method.as_ptr()).data) }
}

fn method_references(method: MethodRef) -> *mut MethodReferences {
    unsafe { core::ptr::addr_of_mut!((*method_data(method)).references) }.cast()
}

/// The lexical scope the method was defined in.
pub(crate) fn method_lexical_scope(method: MethodRef) -> Option<crate::lexical_scope::ScopeRef> {
    unsafe { (*method_references(method)).scope }
}

/// The method's source file (NUL-terminated, or null when it has none) and
/// line.
pub(crate) fn method_location(method: MethodRef) -> (*const c_char, usize) {
    let data = unsafe { &*method_data(method) };
    (data.file.as_ptr().cast(), if data.has_line { data.line } else { 0 })
}

pub(crate) fn nat_rust_method_descriptors(method: MethodRef) -> *const ParamDescriptor {
    unsafe { (*method_data(method)).parameters.cast() }
}

pub(crate) fn nat_rust_mark_method_alias(method: MethodRef) {
    unsafe { (*method_references(method)).alias = true };
}

fn nat_rust_method_is_alias(method: MethodRef) -> bool {
    unsafe { (*method_references(method)).alias }
}

fn nat_rust_original_method(method: MethodRef) -> Option<MethodRef> {
    unsafe { (*method_references(method)).original }
}

/// Appends [kind] or [kind, name] to a parameters Array.
///
/// # Safety
///
/// `array` is a live object, `kind` is a NUL-terminated string, and `name` is
/// null or a NUL-terminated string.
unsafe fn nat_rust_push_parameter(array: *mut c_void, kind: *const c_char, name: *const c_char) -> RubyResult<u64> {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let symbol = |text: *const c_char| {
        crate::symbol_object::intern_symbol(
            unsafe { crate::encoding::raw_slice(text.cast(), strlen(text)) },
            crate::string_object::utf8_encoding(),
        )
    };
    let outcome = (|| {
        let (pair_handle, pair) = Gc::<ArrayObject>::create(2)?;
        let kind = symbol(kind)?;
        let name = if name.is_null() { None } else { Some(symbol(name)?) };
        let _lock = crate::gc::GcLock::new();
        pair_handle.push(kind);
        if let Some(name) = name {
            pair_handle.push(name);
        }
        if let Some(list) = Gc::<ArrayObject>::from_value(Value::from_bits(array as u64)) {
            list.push(pair);
        }
        Ok(0)
    })();
    outcome
}

/// A LocalJumpError's exit value.
pub(crate) fn nat_rust_method_exit_value(env: crate::env::EnvRef, exception: u64, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::send_with_arguments(env, Value::from_bits(exception), c"exit_value", &[]), payload)
}

/// The method's arity, owner, and the method it aliases.
pub(crate) fn method_info(method: MethodRef) -> (i32, Value, Option<MethodRef>) {
    let references = unsafe { &*method_references(method) };
    (unsafe { (*method_data(method)).arity }, Value::from_bits(references.owner as u64), references.original)
}

/// The method's name as a Symbol.
pub(crate) fn nat_rust_method_symbol(method: MethodRef) -> RubyResult<Value> {
    crate::symbol_object::intern_symbol(&method_name(method), core::ptr::null_mut())
}

/// Method#name (0), #original_name (1), or source file (otherwise; nil
/// when there is none) as a UTF-8 String.
pub(crate) fn nat_rust_method_text(method: MethodRef, kind: u8) -> RubyResult<Value> {
    let source = match kind {
        0 => unsafe { &(*method_data(method)).name },
        1 => unsafe { &(*method_data(nat_rust_root_method(method))).name },
        _ => unsafe { &(*method_data(method)).file },
    };
    let outcome = if kind > 1 && !source.is_allocated() {
        Ok(Value::NIL)
    } else {
        crate::string_object::string_from_slice(source.as_slice(), crate::string_object::utf8_encoding())
    };
    outcome
}

pub(crate) fn nat_rust_method_line(method: MethodRef) -> usize {
    let data = unsafe { &*method_data(method) };
    if data.has_line {
        data.line
    } else {
        0
    }
}

/// The method's owner, and whether it is a class and a singleton class.
pub(crate) fn nat_rust_method_body_owner(method: MethodRef, is_class: &mut bool, is_singleton: &mut bool) -> *mut c_void {
    let owner = unsafe { (*method_references(method)).owner };
    let class = crate::object::type_of(Value::from_bits(owner as u64)) == crate::object::CLASS;
    *is_class = class;
    *is_singleton = class && crate::module_object::nat_rust_cvar_singleton_scope(owner);
    owner
}

/// The bytes of the method's name.
pub(crate) fn method_name(method: MethodRef) -> alloc::vec::Vec<u8> {
    let _lock = crate::gc::GcLock::new();
    unsafe { (*method_data(method)).name.as_slice().to_vec() }
}

/// Traces a Method cell's references.
///
/// # Safety
///
/// `method` must be a live Method cell and the outcome slots writable.
pub(crate) unsafe fn trace_method_cell(method: MethodRef, visitor: *mut c_void) {
    unsafe { nat_rust_trace_method_references(method_references(method), visitor) }
}

/// Releases a Method cell's references and strings.
///
/// # Safety
///
/// `method` must be a Method cell that is being destroyed.
pub(crate) unsafe fn drop_method_cell(method: MethodRef) {
    unsafe {
        nat_rust_drop_method_references(method_references(method));
        nat_rust_drop_method_strings(method_data(method));
    }
}

fn set_buffer_slice(buffer: &mut crate::string_buffer::StringBuffer, bytes: &[u8]) {
    if !buffer.set_slice(bytes) {
        crate::abort();
    }
}

/// A Method that runs `block`'s body as `name` in `owner`, closing over a
/// copy of the block's environment.
///
/// # Safety
///
/// `owner` and `block` must be live; `name` must point to `length` bytes.
pub(crate) unsafe fn method_from_block(
    name: crate::symbol_object::SymbolRef,
    owner: crate::module_object::ModuleRef,
    block: crate::block::BlockRef,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let parts = crate::block::block_method_parts(block);
    let method = allocate_method();
    let data = unsafe { &mut *method_data(method) };
    set_buffer_slice(&mut data.name, name.name());
    data.arity = parts.arity;
    data.parameters = parts.parameters;
    data.function = parts.function;
    data.checked_function = parts.checked_function;
    if parts.has_return {
        data.break_point = -1;
    }
    let bound_self = parts.receiver;
    let scope = crate::env::env_lexical_scope(parts.env);
    init_method_references(method, owner.as_void(), scope, parts.from_method.then_some(bound_self));
    unsafe { (*method_references(method)).env = Some(crate::env::nat_rust_copy_env(parts.env)) };
    let (file, line) = crate::env::env_file_line(parts.env);
    if !file.is_null() {
        set_buffer_slice(&mut data.file, unsafe { core::ffi::CStr::from_ptr(file) }.to_bytes());
        data.line = line;
        data.has_line = true;
    }
    method
}

/// A copy of `other` named `name` and owned by `owner`, sharing its closure.
pub(crate) fn method_from_other(
    name: crate::symbol_object::SymbolRef,
    owner: crate::module_object::ModuleRef,
    other: MethodRef,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let method = allocate_method();
    let data = unsafe { &mut *method_data(method) };
    let source = unsafe { &*method_data(other) };
    set_buffer_slice(&mut data.name, name.name());
    data.function = source.function;
    data.checked_function = source.checked_function;
    data.arity = source.arity;
    if source.file.is_allocated() {
        set_buffer_slice(&mut data.file, source.file.as_slice());
    }
    data.line = source.line;
    data.has_line = source.has_line;
    data.break_point = source.break_point;
    data.parameters = source.parameters;
    let scope = unsafe { (*method_references(other)).scope };
    init_method_references(method, owner.as_void(), scope, None);
    let (env, bound_self) = unsafe { ((*method_references(other)).env, (*method_references(other)).bound_self) };
    let references = unsafe { &mut *method_references(method) };
    references.env = env;
    references.bound_self = bound_self;
    references.original = Some(other);
    method
}

/// A Method calling a native function.
///
/// # Safety
///
/// `owner` must be live; `name` must point to `length` bytes and `file`
/// (if not null) be NUL-terminated.
pub(crate) unsafe fn method_from_function(
    name: crate::symbol_object::SymbolRef,
    owner: crate::module_object::ModuleRef,
    scope: Option<crate::lexical_scope::ScopeRef>,
    function: *const c_void,
    checked_function: Option<CheckedMethodFn>,
    arity: core::ffi::c_int,
    break_point: core::ffi::c_int,
    file: *const core::ffi::c_char,
    line: usize,
    parameters: *const c_void,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let method = allocate_method();
    let data = unsafe { &mut *method_data(method) };
    set_buffer_slice(&mut data.name, name.name());
    data.function = function;
    data.checked_function = checked_function;
    data.arity = arity;
    data.break_point = break_point;
    if !file.is_null() {
        set_buffer_slice(&mut data.file, unsafe { core::ffi::CStr::from_ptr(file) }.to_bytes());
    }
    if line != 0 {
        data.line = line;
        data.has_line = true;
    }
    data.parameters = parameters;
    init_method_references(method, owner.as_void(), scope, None);
    method
}

pub(crate) type CheckedMethodFn =
    unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, &mut u64) -> Status;

pub(crate) fn mark_ruby2_keywords(method: MethodRef) -> Result<(), &'static [u8]> {
    let root = nat_rust_root_method(method);
    let data = unsafe { &*method_data(root) };
    let mut parameter = data.parameters.cast::<ParamDescriptor>();
    if parameter.is_null() {
        return Err(b"method not defined in Ruby");
    }
    let mut rest = false;
    loop {
        match unsafe { (*parameter).kind } {
            END if rest => break,
            END | REQUIRED_KEYWORD | KEYWORD | KEYWORD_REST | NO_KEYWORDS => {
                return Err(b"method accepts keywords or post arguments or method does not accept argument splat");
            }
            REQUIRED if rest => {
                return Err(b"method accepts keywords or post arguments or method does not accept argument splat");
            }
            REST => rest = true,
            _ => {}
        }
        parameter = parameter.wrapping_add(1);
    }
    data.ruby2_keywords.store(true, core::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Every method, block, and autoload has a checked entry; one without is a
/// corrupt cell.
pub(crate) fn missing_checked_entry() -> ! {
    crate::errors::write_stderr(b"[FATAL] a method or block has no entry point\n");
    crate::abort()
}

/// Raises ArgumentError for a call whose argument count `parameters` rejects,
/// naming the required keywords.
///
/// # Safety
///
/// `env` is live, and `parameters` points to descriptors ending with an `END`
/// entry whose names are null or NUL-terminated strings.
unsafe fn raise_method_argc(
    env: crate::env::EnvRef,
    parameters: *const ParamDescriptor,
    arity: &MethodArity,
    positional: usize,
    total: usize,
    payload: &mut u64,
) -> Status {
    extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
        fn strlen(text: *const c_char) -> usize;
    }
    let mut required = 0usize;
    let mut cursor = parameters;
    while unsafe { (*cursor).kind } != END {
        if unsafe { (*cursor).kind } == REQUIRED_KEYWORD {
            required = required.wrapping_add(1);
        }
        cursor = cursor.wrapping_add(1);
    }
    let names = if required == 0 {
        core::ptr::null_mut()
    } else {
        unsafe { malloc(required.wrapping_mul(core::mem::size_of::<crate::args::NativeString>())) }.cast::<crate::args::NativeString>()
    };
    let mut written = 0usize;
    cursor = parameters;
    while !names.is_null() && unsafe { (*cursor).kind } != END {
        if unsafe { (*cursor).kind } == REQUIRED_KEYWORD {
            let name = unsafe { (*cursor).name };
            let length = if name.is_null() { 0 } else { unsafe { strlen(name) } };
            unsafe { names.wrapping_add(written).write(crate::args::NativeString::borrowed(name.cast(), length)) };
            written = written.wrapping_add(1);
        }
        cursor = cursor.wrapping_add(1);
    }
    let count = if arity.keywords { positional } else { total };
    let max = if arity.rest { usize::MAX } else { arity.max };
    let status = unsafe { crate::write_outcome(crate::args::nat_rust_check_argc(env, count, arity.min, max, names, written), payload) };
    unsafe { free(names.cast()) };
    status
}

/// Calls `method` on `receiver` with a native `Args` frame: checks its
/// arity, runs the body in a new frame, and turns `return`/`break` exits
/// that target this method into results.
///
/// # Safety
///
/// `env`, `method`, `args`, and `block` (if not null) must be live, and the
/// output slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_call_method(
    env: crate::env::EnvRef,
    method: MethodRef,
    receiver: Value,
    args: *mut c_void,
    block: Option<crate::block::BlockRef>,
    exit: *mut CheckedExit,
    payload: &mut u64,
) -> Status {
    let data = unsafe { &*method_data(method) };
    let references = unsafe { &*method_references(method) };
    let incoming = unsafe { crate::args::frame(args) };
    let mut marked_frame = None;
    if let Some(hash) = incoming.cursor.keyword_hash() {
        let root = nat_rust_root_method(method);
        if unsafe { (*method_data(root)).ruby2_keywords.load(core::sync::atomic::Ordering::Relaxed) }
            && crate::hash_object::hash_len(hash) != 0
        {
            match crate::args::Args::with_marked_keywords(env, incoming, hash) {
                Ok(frame) => marked_frame = Some(frame),
                Err(exit) => return crate::write_value_outcome(Err(exit), payload),
            }
        }
    }
    let marked_args = marked_frame.as_ref().map(|frame| crate::args::NativeArgs::borrowed(frame.start(), frame.len(), false));
    let args = marked_args.as_ref().map_or(args, |args| args.as_ptr().cast_mut());
    if references.env.is_some() && !data.parameters.is_null() {
        let (_, total, has_keywords) = unsafe { (*args.cast::<crate::args::ArgsCursor>()).window() };
        let positional = total.wrapping_sub(usize::from(has_keywords));
        let parameters = data.parameters.cast::<ParamDescriptor>();
        let mut arity = MethodArity { min: 0, max: 0, rest: false, keywords: false };
        if !unsafe { nat_rust_method_arity_matches(parameters, positional, total, &mut arity) } {
            let status = unsafe { raise_method_argc(env, parameters, &arity, positional, total, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
    }
    let (file, line) = crate::env::env_file_line(env);
    let mut frame = crate::env::StackEnv::method_frame(references.env, Some(env), method, references.scope, block, file, line);
    let receiver = references.bound_self.unwrap_or(receiver);
    let calling_block = block.filter(|&block| crate::block::block_calling_env(block).is_none());
    if let Some(block) = calling_block {
        crate::block::set_block_calling_env(block, Some(env));
    }
    let checked = data.checked_function.is_some();
    let status = if let Some(function) = data.checked_function {
        unsafe { function(frame.as_env(), receiver, args, block, payload) }
    } else {
        missing_checked_entry()
    };
    if let Some(block) = calling_block {
        crate::block::set_block_calling_env(block, None);
    }
    let catches_exits = checked || data.break_point == -1 || data.break_point > 0;
    if matches!(status, Status::Ok) || !catches_exits {
        return status;
    }
    unsafe { nat_rust_finish_method(env, i64::from(data.break_point), status, payload, if checked { exit } else { core::ptr::null_mut() }) }
}

/// Calls `method`, reporting a `return` or `break` exit that escapes it as
/// its status.
pub(crate) fn nat_rust_invoke_bound_method(
    env: crate::env::EnvRef,
    receiver: Value,
    method: MethodRef,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let mut exit = CheckedExit { status: Status::Ok, payload: 0 };
    let status = unsafe { nat_rust_call_method(env, method, receiver, args.as_ptr().cast_mut(), block, &mut exit, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    if matches!(exit.status, Status::Ok) {
        return Status::Ok;
    }
    *payload = exit.payload;
    core::mem::replace(&mut exit.status, Status::Ok)
}

/// The module or class that owns `method`.
pub(crate) fn method_owner(method: MethodRef) -> *mut c_void {
    unsafe { (*method_references(method)).owner }
}

/// The state of one `super` lookup: the class to search from and the name,
/// interned on first use.
#[repr(C)]
pub(crate) struct SuperLookup {
    pub(crate) env: crate::env::EnvRef,
    pub(crate) class: *mut c_void,
    pub(crate) name: *mut c_void,
}

// Finds `original`'s name in the lookup class's ancestors, after `anchor`.
fn lookup_super(
    lookup: &mut SuperLookup,
    original: MethodRef,
    anchor: MethodRef,
    anchor_found: &mut bool,
) -> RubyResult<Option<MethodRef>> {
    if lookup.name.is_null() {
        lookup.name = nat_rust_method_symbol(original)?.to_bits() as *mut c_void;
    }
    let anchor_name = nat_rust_method_symbol(anchor)?.to_bits() as *mut c_void;
    Ok(crate::module_object::find_method_after(lookup.class, lookup.name, anchor_name, anchor, anchor_found))
}
