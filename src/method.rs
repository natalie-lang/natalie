use crate::{
    args::nat_rust_argc_matches, exception_object::{is_return_jump, matches_jump},
    instance_variables::{allocate, SymbolTable}, nat_rust_append_symbol, nat_rust_visit_cell,
    nat_rust_visit_value, Status, Value,
};
use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::null_mut;

// A present entry without a method is an explicit undef. The visibility tag
// matches MethodVisibility in the native runtime.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct TableMethod {
    pub(crate) method: *mut c_void,
    pub(crate) visibility: u32,
}

pub(crate) type MethodTable = SymbolTable<TableMethod>;

pub(crate) struct MethodCache {
    version: c_int,
    table: MethodTable,
}

extern "C" {
    fn free(address: *mut c_void);
}

// The native module owns the table pointer and serializes access with the GC
// lock. The GC owns method cells, including those referenced by copied tables.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_table_drop(table: *mut MethodTable) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_table_copy(
    source: *const MethodTable,
) -> *mut MethodTable {
    unsafe { source.as_ref() }.map_or(null_mut(), |source| allocate(source.copy()))
}

pub(crate) unsafe fn table_method(
    table: *const MethodTable,
    name: *mut c_void,
) -> Option<TableMethod> {
    let table = unsafe { table.as_ref() }?;
    unsafe { table.find(name).as_ref() }.map(|entry| entry.value)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_table_set(
    owner: *mut *mut MethodTable,
    name: *mut c_void,
    method: *mut c_void,
    visibility: u32,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(MethodTable::new(32))) };
    }
    let table = unsafe { &mut *owner.read() };
    store_method(table, name, method, visibility);
}

fn store_method(table: &mut MethodTable, name: *mut c_void, method: *mut c_void, visibility: u32) {
    let value = TableMethod { method, visibility };
    let (entry, inserted) = table.insert(name, value);
    if !inserted {
        unsafe { (*entry).value = value };
    }
}

// Cache access happens under the native dispatch lock. A cache is allocated
// on the first successful lookup, including lookup of an explicit undef.
pub(crate) unsafe fn cached_method(
    cache: *const MethodCache,
    current_version: c_int,
    name: *mut c_void,
) -> Option<TableMethod> {
    let cache = unsafe { cache.as_ref() }?;
    if cache.version != current_version {
        return None;
    }
    unsafe { table_method(&cache.table, name) }
}

pub(crate) unsafe fn cache_method(
    owner: *mut *mut MethodCache,
    current_version: c_int,
    name: *mut c_void,
    entry: TableMethod,
) {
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

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_cache_drop(cache: *mut MethodCache) {
    if !cache.is_null() {
        unsafe {
            cache.drop_in_place();
            free(cache.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_method_cache(
    cache: *const MethodCache,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(cache) = (unsafe { cache.as_ref() }) else { return Status::Ok };
    unsafe { nat_rust_trace_method_table(&cache.table, visitor, native_exception, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_table_remove(
    table: *mut MethodTable,
    name: *mut c_void,
) -> bool {
    let Some(table) = (unsafe { table.as_mut() }) else { return false };
    let entry = table.unlink(name);
    if entry.is_null() {
        return false;
    }
    unsafe { free(entry.cast()) };
    true
}

/// # Safety
///
/// The slots and symbol must be live. The caller holds the method-table lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mutate_method_table(
    table: *mut *mut MethodTable,
    name: *mut c_void,
    remove: bool,
    visibility: u32,
) -> bool {
    if remove {
        let current = unsafe { table.read() };
        if !unsafe { table_method(current, name) }.is_some_and(|entry| !entry.method.is_null()) {
            return false;
        }
        unsafe { nat_rust_method_table_remove(current, name) }
    } else {
        unsafe { nat_rust_method_table_set(table, name, null_mut(), visibility) };
        true
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_snapshot_method_names(
    table: *const MethodTable,
    visibility_mask: u32,
    result: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let entry = unsafe { &*entry };
        let visibility = match entry.value.visibility {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => 0,
        };
        if visibility & visibility_mask == 0 {
            continue;
        }
        let status = unsafe { nat_rust_append_symbol(result, entry.name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_method_table(
    table: *const MethodTable,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, method) = unsafe { ((*entry).name, (*entry).value.method) };
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_cell(visitor, method, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

// The native Method cell supplies inline storage for these GC references.
pub(crate) struct MethodReferences {
    owner: *mut c_void,
    scope: *mut c_void,
    env: *mut c_void,
    original: *mut c_void,
    bound_self: Option<Value>,
    // An alias keeps its original definition's place for super lookup.
    alias: bool,
}

const _: () = assert!(core::mem::size_of::<MethodReferences>() <= 56);
const _: () = assert!(core::mem::align_of::<MethodReferences>() <= 8);

#[repr(C)]
pub(crate) struct MethodInvocation {
    env: *mut c_void,
    scope: *mut c_void,
    bound_self: Value,
    has_bound_self: bool,
}

// Construction receives uninitialized storage. The remaining entry points
// receive live payloads and valid output slots where applicable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_method_references(
    references: *mut MethodReferences,
    owner: *mut c_void,
    scope: *mut c_void,
    env: *mut c_void,
    bound_self: *const Value,
) {
    let bound_self = unsafe { bound_self.as_ref() }.copied();
    unsafe {
        references.write(MethodReferences {
            owner,
            scope,
            env,
            original: core::ptr::null_mut(),
            bound_self,
            alias: false,
        })
    };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_method_env(
    references: *mut MethodReferences,
    env: *mut c_void,
) {
    unsafe { (*references).env = env };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_set_method_alias(references: *mut MethodReferences) {
    unsafe { (*references).alias = true };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_references_alias(references: *const MethodReferences) -> bool {
    unsafe { (*references).alias }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_method_closure(
    destination: *mut MethodReferences,
    source: *const MethodReferences,
    original: *mut c_void,
) {
    let source = unsafe { &*source };
    let destination = unsafe { &mut *destination };
    destination.env = source.env;
    destination.bound_self = source.bound_self;
    destination.original = original;
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_method_references(references: *mut MethodReferences) {
    unsafe { references.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_method_invocation(
    references: *const MethodReferences,
    result: *mut MethodInvocation,
) {
    let references = unsafe { &*references };
    unsafe {
        result.write(MethodInvocation {
            env: references.env,
            scope: references.scope,
            bound_self: references.bound_self.unwrap_or(Value::NIL),
            has_bound_self: references.bound_self.is_some(),
        })
    };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_env(references: *const MethodReferences) -> *mut c_void {
    unsafe { (*references).env }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_owner(references: *const MethodReferences) -> *mut c_void {
    unsafe { (*references).owner }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_scope(references: *const MethodReferences) -> *mut c_void {
    unsafe { (*references).scope }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_original(references: *const MethodReferences) -> *mut c_void {
    unsafe { (*references).original }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_method_references(
    references: *const MethodReferences,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let references = unsafe { &*references };
    let visit = |child| unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
    let status = visit(references.owner);
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = visit(references.env);
    if !matches!(status, Status::Ok) {
        return status;
    }
    if let Some(value) = references.bound_self {
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    let status = visit(references.original);
    if !matches!(status, Status::Ok) {
        return status;
    }
    visit(references.scope)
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_arity_matches(
    mut parameters: *const ParamDescriptor,
    positional: usize,
    total: usize,
    mismatch: *mut MethodArity,
) -> bool {
    let mut arity = MethodArity {
        min: 0,
        max: 0,
        rest: false,
        keywords: false,
    };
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
    unsafe { mismatch.write(arity) };
    false
}

extern "C" {
}

/// # Safety
///
/// The method and its alias chain remain live throughout the call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_root_method(mut method: *const c_void) -> *const c_void {
    loop {
        let original = unsafe { nat_rust_original_method(method) };
        if original.is_null() {
            return method;
        }
        method = original;
    }
}

/// # Safety
///
/// The lookup state, method chain, and output slots must remain live during
/// native lookup.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_resolve_super(
    lookup: *mut c_void,
    current: *const c_void,
    method: *mut *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let original = unsafe { nat_rust_root_method(current) };
    let mut anchor_found = false;
    // As in MRI, super from an alias continues after the original
    // definition, and super from a copied method continues after the
    // installed copy. Both use the original method's name.
    let alias = unsafe { nat_rust_method_is_alias(current) };
    let (first, second) = if alias { (original, current) } else { (current, original) };
    let status = unsafe {
        nat_rust_lookup_super(lookup, original, first, &mut anchor_found, method, native_exception, payload)
    };
    // The preferred anchor can be absent from the receiver's ancestors, as
    // with a body copied onto another object. Then try the other one.
    if matches!(status, Status::Ok) && !anchor_found && original != current {
        return unsafe {
            nat_rust_lookup_super(lookup, original, second, &mut anchor_found, method, native_exception, payload)
        };
    }
    status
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
    env: *mut c_void,
    receiver_class: *mut c_void,
    defined: bool,
    visibility: c_int,
    minimum: c_int,
    caller: *const Value,
    access: *mut MethodAccess,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    const PROTECTED: c_int = 1;

    let result = if !defined {
        MethodAccess::Undefined
    } else if visibility >= minimum {
        MethodAccess::Allowed
    } else if visibility == PROTECTED {
        let mut allowed = false;
        if !caller.is_null() {
            let status = unsafe {
                nat_rust_protected_caller(
                    env, caller.read(), receiver_class, &mut allowed, native_exception, payload,
                )
            };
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_method_parameters(
    mut parameters: *const ParamDescriptor,
    arity: c_int,
    as_proc: bool,
    array: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let required = if as_proc { c"opt" } else { c"req" };
    let push = |kind: &CStr, name: *const c_char| unsafe {
        nat_rust_push_parameter(array, kind.as_ptr(), name, native_exception, payload)
    };

    // Fixed-arity native methods have no names. Variadic native methods
    // reflect as one anonymous rest parameter.
    if parameters.is_null() {
        if arity < 0 {
            return push(c"rest", core::ptr::null());
        }
        let mut remaining = arity;
        while remaining > 0 {
            let status = push(required, core::ptr::null());
            if !matches!(status, Status::Ok) {
                return status;
            }
            remaining = remaining.wrapping_sub(1);
        }
        return Status::Ok;
    }

    loop {
        let descriptor = unsafe { &*parameters };
        let kind = match descriptor.kind {
            END => return Status::Ok,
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
        let status = push(kind, descriptor.name);
        if !matches!(status, Status::Ok) {
            return status;
        }
        parameters = parameters.wrapping_add(1);
    }
}

/// # Safety
///
/// The environment, payload, and native exception slot must be live. A Ruby
/// exit carries a live exception or throw pointer. A non-null checked exit
/// slot must be writable and distinct from the payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_finish_method(
    env: *mut c_void,
    return_point: i64,
    status: Status,
    payload: *mut u64,
    exit: *mut CheckedExit,
    native_exception: *mut c_void,
) -> Status {
    if matches!(status, Status::RubyException) {
        let exception = unsafe { payload.read() };
        // Block-backed methods can accept a return without a specific token.
        let matches_return = if return_point == -1 {
            unsafe { is_return_jump(exception) }
        } else {
            return_point > 0 && unsafe { matches_jump(exception, return_point) }
        };
        if matches_return {
            return unsafe { nat_rust_method_exit_value(env, exception, native_exception, payload) };
        }
    }

    unsafe { forward_checked_exit(status, payload, exit) }
}

/// # Safety
///
/// The payload must be initialized for Ruby exits. A non-null exit slot
/// must be writable and distinct from the payload.
pub(crate) unsafe fn forward_checked_exit(
    status: Status,
    payload: *mut u64,
    exit: *mut CheckedExit,
) -> Status {
    if !exit.is_null() && matches!(status, Status::RubyException | Status::RubyThrow) {
        unsafe {
            exit.write(CheckedExit {
                status,
                payload: payload.read(),
            });
            payload.write(Value::NIL.to_bits());
        }
        return Status::Ok;
    }
    status
}

/// A Method cell: the cell header, then this. C++ (method.hpp) mirrors it
/// as `Method::Data` and fills it in after `nat_rust_allocate_method`.
#[repr(C)]
pub(crate) struct MethodData {
    name: crate::string_buffer::StringBuffer,
    references: [u64; 7],
    function: *const c_void,
    checked_function: *const c_void,
    arity: core::ffi::c_int,
    break_point: core::ffi::c_int,
    // Null bytes means the method has no source file.
    file: crate::string_buffer::StringBuffer,
    line: usize,
    has_line: bool,
    parameters: *const c_void,
}

const METHOD_KIND: u8 = 10;

/// The method's checked entry, which identifies its implementation.
///
/// # Safety
///
/// `method` is a live Method cell.
pub(crate) unsafe fn method_entry(method: *const c_void) -> *const c_void {
    unsafe { (*method_data(method)).checked_function }
}

/// # Safety
///
/// `method` is a live Method cell.
pub(crate) unsafe fn method_arity(method: *const c_void) -> c_int {
    unsafe { (*method_data(method)).arity }
}
const METHOD_DATA_OFFSET: usize = 8;
const METHOD_SIZE: usize = METHOD_DATA_OFFSET + core::mem::size_of::<MethodData>();

/// A zeroed Method cell for C++ to fill in.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_allocate_method() -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let cell = unsafe { nat_rust_heap_allocate(METHOD_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    let empty = || crate::string_buffer::StringBuffer { bytes: core::ptr::null_mut(), length: 0, capacity: 0 };
    unsafe {
        cell.write(METHOD_KIND);
        cell.wrapping_add(METHOD_DATA_OFFSET).cast::<MethodData>().write(MethodData {
            name: empty(),
            references: [0; 7],
            function: core::ptr::null(),
            checked_function: core::ptr::null(),
            arity: 0,
            break_point: 0,
            file: empty(),
            line: 0,
            has_line: false,
            parameters: core::ptr::null(),
        });
    }
    cell.cast()
}

/// Frees a Method's name and file. C++ drops the references separately.
///
/// # Safety
///
/// `data` must be a Method's payload, not used again afterwards.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_method_strings(data: *mut MethodData) {
    extern "C" {
        fn free(pointer: *mut c_void);
    }
    unsafe {
        free((*data).name.bytes.cast());
        free((*data).file.bytes.cast());
    }
}

const _: () = assert!(core::mem::size_of::<MethodReferences>() <= core::mem::size_of::<[u64; 7]>());
const _: () = assert!(core::mem::size_of::<MethodData>() == 152);

// A protected method is callable from a self of the receiver's class.
unsafe fn nat_rust_protected_caller(
    _env: *mut c_void, caller: Value, receiver_class: *mut c_void, allowed: *mut bool, _native_exception: *mut c_void, _payload: *mut u64,
) -> Status {
    unsafe { allowed.write(crate::object::nat_rust_value_is_a(caller, Value::from_bits(receiver_class as u64))) };
    Status::Ok
}

fn method_data(method: *const c_void) -> *mut MethodData {
    method.cast::<u8>().wrapping_add(METHOD_DATA_OFFSET).cast_mut().cast()
}

fn method_references(method: *const c_void) -> *mut MethodReferences {
    unsafe { core::ptr::addr_of_mut!((*method_data(method)).references) }.cast()
}

/// The lexical scope the method was defined in.
///
/// # Safety
///
/// `method` must be a live Method.
pub(crate) unsafe fn method_lexical_scope(method: *const c_void) -> *mut c_void {
    unsafe { (*method_references(method)).scope }
}

/// The method's source file (NUL-terminated, or null when it has none) and
/// line.
///
/// # Safety
///
/// `method` must be a live Method.
pub(crate) unsafe fn method_location(method: *const c_void) -> (*const c_char, usize) {
    let data = unsafe { &*method_data(method) };
    (data.file.bytes.cast_const().cast(), if data.has_line { data.line } else { 0 })
}

/// # Safety
///
/// `method` must be a live Method.
pub(crate) unsafe fn nat_rust_method_descriptors(method: *const c_void) -> *const ParamDescriptor {
    unsafe { (*method_data(method)).parameters.cast() }
}

/// # Safety
///
/// `method` must be a live Method.
pub(crate) unsafe fn nat_rust_mark_method_alias(method: *mut c_void) {
    unsafe { nat_rust_set_method_alias(method_references(method)) };
}

unsafe fn nat_rust_method_is_alias(method: *const c_void) -> bool {
    unsafe { nat_rust_method_references_alias(method_references(method)) }
}

unsafe fn nat_rust_original_method(method: *const c_void) -> *const c_void {
    unsafe { nat_rust_method_original(method_references(method)) }
}

// Appends [kind] or [kind, name] to a parameters Array.
unsafe fn nat_rust_push_parameter(array: *mut c_void, kind: *const c_char, name: *const c_char, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let symbol = |text: *const c_char| {
        let mut detail = 0;
        let status = unsafe {
            crate::symbol_object::nat_rust_intern_symbol(text.cast(), strlen(text), crate::string_object::utf8_encoding(), native_exception, &mut detail)
        };
        crate::read_value_outcome(status, detail)
    };
    let outcome = (|| {
        let (pair_handle, pair) = crate::array_object::ArrayHandle::create(2, native_exception)?;
        let kind = symbol(kind)?;
        let name = if name.is_null() { None } else { Some(symbol(name)?) };
        let _lock = crate::gc::GcLock::new();
        unsafe {
            pair_handle.push_locked(kind);
            if let Some(name) = name {
                pair_handle.push_locked(name);
            }
        }
        if let Some(list) = crate::array_object::ArrayHandle::from_value(Value::from_bits(array as u64)) {
            unsafe { list.push_locked(pair) };
        }
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

/// A LocalJumpError's exit value.
///
/// # Safety
///
/// `exception` must be a live exception and the outcome slots writable.
pub(crate) unsafe fn nat_rust_method_exit_value(env: *mut c_void, exception: u64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(crate::send_with_arguments(env, Value::from_bits(exception), c"exit_value", &[], native_exception), payload) }
}

/// The method's arity, owner, and the method it aliases (or null).
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn nat_rust_method_info(method: *const c_void, owner: *mut Value, original: *mut *const c_void) -> i32 {
    let references = unsafe { &*method_references(method) };
    unsafe {
        owner.write(Value::from_bits(references.owner as u64));
        original.write(references.original);
        (*method_data(method)).arity
    }
}

/// The method's name as a Symbol.
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn nat_rust_method_symbol(method: *const c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let name = unsafe { &(*method_data(method)).name };
    unsafe { crate::symbol_object::nat_rust_intern_symbol(name.bytes, name.length, core::ptr::null_mut(), native_exception, payload) }
}

/// Method#name (0), #original_name (1), or source file (otherwise; nil
/// when there is none) as a UTF-8 String.
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn nat_rust_method_text(method: *const c_void, kind: u8, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let source = match kind {
        0 => unsafe { &(*method_data(method)).name },
        1 => unsafe { &(*method_data(nat_rust_root_method(method))).name },
        _ => unsafe { &(*method_data(method)).file },
    };
    let outcome = if kind > 1 && source.bytes.is_null() {
        Ok(Value::NIL)
    } else {
        crate::string_object::string_from_bytes(source.bytes, source.length, crate::string_object::utf8_encoding(), native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn nat_rust_method_line(method: *const c_void) -> usize {
    let data = unsafe { &*method_data(method) };
    if data.has_line { data.line } else { 0 }
}

/// The method's owner, and whether it is a class and a singleton class.
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn nat_rust_method_body_owner(method: *mut c_void, is_class: *mut bool, is_singleton: *mut bool) -> *mut c_void {
    let owner = unsafe { (*method_references(method)).owner };
    let class = unsafe { crate::object::nat_rust_value_type(Value::from_bits(owner as u64)) } == crate::object::CLASS;
    unsafe {
        is_class.write(class);
        is_singleton.write(class && crate::module_object::nat_rust_cvar_singleton_scope(owner));
    }
    owner
}

/// The bytes of the method's name.
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn method_name_bytes(method: *const c_void) -> (*const u8, usize) {
    let name = unsafe { &(*method_data(method)).name };
    (name.bytes, name.length)
}

/// Traces a Method cell's references.
///
/// # Safety
///
/// `method` must be a live Method cell and the outcome slots writable.
pub(crate) unsafe fn trace_method_cell(method: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_trace_method_references(method_references(method), visitor, native_exception, payload) }
}

/// Releases a Method cell's references and strings.
///
/// # Safety
///
/// `method` must be a Method cell that is being destroyed.
pub(crate) unsafe fn drop_method_cell(method: *mut c_void) {
    unsafe {
        nat_rust_drop_method_references(method_references(method));
        nat_rust_drop_method_strings(method_data(method));
    }
}

fn set_buffer(buffer: &mut crate::string_buffer::StringBuffer, bytes: *const u8, length: usize) {
    extern "C" {
        fn abort() -> !;
    }
    if !buffer.set(bytes, length) {
        unsafe { abort() };
    }
}

/// A Method that runs `block`'s body as `name` in `owner`, closing over a
/// copy of the block's environment.
///
/// # Safety
///
/// `owner` and `block` must be live; `name` must point to `length` bytes.
pub(crate) unsafe fn method_from_block(name: *const u8, length: usize, owner: *mut c_void, block: *const c_void) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let parts = unsafe { crate::block::block_method_parts(block) };
    let method = unsafe { nat_rust_allocate_method() };
    let data = unsafe { &mut *method_data(method) };
    set_buffer(&mut data.name, name, length);
    data.arity = parts.arity;
    data.parameters = parts.parameters;
    data.function = parts.function;
    data.checked_function = parts.checked_function;
    if parts.has_return {
        data.break_point = -1;
    }
    let bound_self = parts.receiver;
    let scope = unsafe { crate::env::env_lexical_scope(parts.env) };
    unsafe {
        nat_rust_init_method_references(method_references(method), owner, scope, core::ptr::null_mut(), if parts.from_method { &bound_self } else { core::ptr::null() });
        nat_rust_set_method_env(method_references(method), crate::env::nat_rust_copy_env(parts.env));
    }
    let (file, line) = unsafe { crate::env::env_file_line(parts.env) };
    if !file.is_null() {
        extern "C" {
            fn strlen(text: *const core::ffi::c_char) -> usize;
        }
        set_buffer(&mut data.file, file.cast(), unsafe { strlen(file) });
        data.line = line;
        data.has_line = true;
    }
    method
}

/// A copy of `other` named `name` and owned by `owner`, sharing its closure.
///
/// # Safety
///
/// `owner` and `other` must be live; `name` must point to `length` bytes.
pub(crate) unsafe fn method_from_other(name: *const u8, length: usize, owner: *mut c_void, other: *mut c_void) -> *mut c_void {
    let _lock = crate::gc::GcLock::new();
    let method = unsafe { nat_rust_allocate_method() };
    let data = unsafe { &mut *method_data(method) };
    let source = unsafe { &*method_data(other) };
    set_buffer(&mut data.name, name, length);
    data.function = source.function;
    data.checked_function = source.checked_function;
    data.arity = source.arity;
    if !source.file.bytes.is_null() {
        set_buffer(&mut data.file, source.file.bytes, source.file.length);
    }
    data.line = source.line;
    data.has_line = source.has_line;
    data.break_point = source.break_point;
    data.parameters = source.parameters;
    let scope = unsafe { (*method_references(other)).scope };
    unsafe {
        nat_rust_init_method_references(method_references(method), owner, scope, core::ptr::null_mut(), core::ptr::null());
        nat_rust_copy_method_closure(method_references(method), method_references(other), other);
    }
    method
}

/// A Method calling a native function.
///
/// # Safety
///
/// `owner` must be live; `name` must point to `length` bytes and `file`
/// (if not null) be NUL-terminated.
pub(crate) unsafe fn method_from_function(
    name: *const u8, length: usize, owner: *mut c_void, scope: *mut c_void, function: *const c_void, checked_function: *const c_void,
    arity: core::ffi::c_int, break_point: core::ffi::c_int, file: *const core::ffi::c_char, line: usize, parameters: *const c_void,
) -> *mut c_void {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let _lock = crate::gc::GcLock::new();
    let method = unsafe { nat_rust_allocate_method() };
    let data = unsafe { &mut *method_data(method) };
    set_buffer(&mut data.name, name, length);
    data.function = function;
    data.checked_function = checked_function;
    data.arity = arity;
    data.break_point = break_point;
    if !file.is_null() {
        set_buffer(&mut data.file, file.cast(), unsafe { strlen(file) });
    }
    if line != 0 {
        data.line = line;
        data.has_line = true;
    }
    data.parameters = parameters;
    unsafe { nat_rust_init_method_references(method_references(method), owner, scope, core::ptr::null_mut(), core::ptr::null()) };
    method
}

pub(crate) type CheckedMethodFn = unsafe extern "C" fn(*mut c_void, Value, *mut c_void, *mut c_void, *mut c_void, *mut u64) -> Status;

extern "C" {
    // Calls a C++ method body, capturing anything it throws.
    pub(crate) fn nat_rust_call_native_method_fn(
        function: *const c_void, env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

// Raises ArgumentError for a call whose argument count `parameters` rejects,
// naming the required keywords.
unsafe fn raise_method_argc(
    env: *mut c_void, parameters: *const ParamDescriptor, arity: &MethodArity, positional: usize, total: usize, native_exception: *mut c_void,
    payload: *mut u64,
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
    let status = unsafe { crate::args::nat_rust_check_argc(env, count, arity.min, max, names, written, native_exception, payload) };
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
    env: *mut c_void, method: *const c_void, receiver: Value, args: *mut c_void, block: *mut c_void, exit: *mut CheckedExit,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let data = unsafe { &*method_data(method) };
    let references = unsafe { &*method_references(method) };
    if !references.env.is_null() && !data.parameters.is_null() {
        let (_, total, has_keywords) = unsafe { (*args.cast::<crate::args::ArgsCursor>()).window() };
        let positional = total.wrapping_sub(usize::from(has_keywords));
        let parameters = data.parameters.cast::<ParamDescriptor>();
        let mut arity = MethodArity { min: 0, max: 0, rest: false, keywords: false };
        if !unsafe { nat_rust_method_arity_matches(parameters, positional, total, &mut arity) } {
            let status = unsafe { raise_method_argc(env, parameters, &arity, positional, total, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
    }
    let (file, line) = unsafe { crate::env::env_file_line(env) };
    let mut frame = crate::env::StackEnv::method_frame(references.env, env, method, references.scope, block, file, line);
    let receiver = references.bound_self.unwrap_or(receiver);
    let set_calling_env = !block.is_null() && unsafe { crate::block::block_calling_env(block) }.is_null();
    if set_calling_env {
        unsafe { crate::block::set_block_calling_env(block, env) };
    }
    let checked = !data.checked_function.is_null();
    let status = if checked {
        let function: CheckedMethodFn = unsafe { core::mem::transmute(data.checked_function) };
        unsafe { function(frame.as_env(), receiver, args, block, native_exception, payload) }
    } else {
        unsafe { nat_rust_call_native_method_fn(data.function, frame.as_env(), receiver, args, block, native_exception, payload) }
    };
    if set_calling_env {
        unsafe { crate::block::set_block_calling_env(block, core::ptr::null_mut()) };
    }
    let catches_exits = checked || data.break_point == -1 || data.break_point > 0;
    if matches!(status, Status::Ok) || !catches_exits {
        return status;
    }
    unsafe { nat_rust_finish_method(env, i64::from(data.break_point), status, payload, if checked { exit } else { core::ptr::null_mut() }, native_exception) }
}

/// Calls `method`, reporting a `return` or `break` exit that escapes it as
/// its status.
///
/// # Safety
///
/// As for `nat_rust_call_method`.
pub(crate) unsafe fn nat_rust_invoke_bound_method(
    env: *mut c_void, receiver: Value, method: *const c_void, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut exit = CheckedExit { status: Status::Ok, payload: 0 };
    let status = unsafe { nat_rust_call_method(env, method, receiver, args, block, &mut exit, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    if matches!(exit.status, Status::Ok) {
        return Status::Ok;
    }
    unsafe { payload.write(exit.payload) };
    core::mem::replace(&mut exit.status, Status::Ok)
}

/// The module or class that owns `method`.
///
/// # Safety
///
/// `method` must be a live Method cell.
pub(crate) unsafe fn method_owner(method: *const c_void) -> *mut c_void {
    unsafe { (*method_references(method)).owner }
}

/// The state of one `super` lookup: the class to search from and the name,
/// interned on first use.
#[repr(C)]
pub(crate) struct SuperLookup {
    pub(crate) env: *mut c_void,
    pub(crate) class: *mut c_void,
    pub(crate) name: *mut c_void,
}

// Finds `original`'s name in the lookup class's ancestors, after `anchor`.
unsafe fn nat_rust_lookup_super(
    lookup: *mut c_void, original: *const c_void, anchor: *const c_void, anchor_found: *mut bool, method: *mut *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let lookup = unsafe { &mut *lookup.cast::<SuperLookup>() };
    let intern = |method: *const c_void| {
        let (bytes, length) = unsafe { method_name_bytes(method) };
        let _lock = crate::gc::GcLock::new();
        let mut detail = 0;
        let status = unsafe { crate::symbol_object::nat_rust_intern_symbol(bytes, length, core::ptr::null_mut(), native_exception, &mut detail) };
        crate::read_value_outcome(status, detail)
    };
    let outcome = (|| {
        if lookup.name.is_null() {
            lookup.name = intern(original)?.to_bits() as *mut c_void;
        }
        let anchor_name = intern(anchor)?.to_bits() as *mut c_void;
        let found = crate::module_object::find_method_after(lookup.class, lookup.name, anchor_name, anchor, anchor_found);
        unsafe { method.write(found) };
        Ok(Value::NIL)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}
