use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    args::nat_rust_argc_matches, instance_variables::SymbolTable, nat_rust_visit_cell, nat_rust_visit_value, RubyResult, Status, Value,
};
use alloc::boxed::Box;
use core::{
    cell::{Cell, OnceCell},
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

// An eight-way cache owned by one Ruby thread. The collector visits it
// while all other threads are stopped. Updates hold the GC lock so a stopped
// thread cannot leave a partially written entry.
const SMALL_SETS: usize = 4;
const DISPATCH_SETS: usize = 128;
const DISPATCH_WAYS: usize = 8;
type DispatchSet = [Cell<Option<DispatchEntry>>; DISPATCH_WAYS];

// The current method identifies both the original name and where to
// resume lookup, including aliases and copies installed by define_method.
#[derive(Clone, Copy)]
struct SuperEntry {
    scope: crate::module_object::ModuleRef,
    current: MethodRef,
    found: MethodRef,
}

const SUPER_SLOTS: usize = 32;

pub(crate) struct DispatchCache {
    supers: OnceCell<Box<[Cell<Option<SuperEntry>>; SUPER_SLOTS]>>,
    pub(crate) constants: crate::constant::ConstantCache,
    version: Cell<u64>,
    small: [DispatchSet; SMALL_SETS],
    full: OnceCell<Box<[DispatchSet; DISPATCH_SETS]>>,
}

#[derive(Clone, Copy)]
struct DispatchEntry {
    scope: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    found: TableMethod,
}

impl DispatchCache {
    // Keep the cache initializer's temporary storage off the hot send frame.
    #[cold]
    #[inline(never)]
    pub(crate) fn new() -> Box<Self> {
        Box::new(Self {
            constants: crate::constant::ConstantCache::new(),
            supers: OnceCell::new(),
            version: Cell::new(0),
            small: [const { [const { Cell::new(None) }; DISPATCH_WAYS] }; SMALL_SETS],
            full: OnceCell::new(),
        })
    }

    fn sets(&self) -> &[DispatchSet] {
        match self.full.get() {
            Some(full) => &full[..],
            None => &self.small,
        }
    }

    fn choices(&self, scope: *mut c_void, name: crate::symbol_object::SymbolRef) -> [&DispatchSet; 2] {
        let key = (scope as u64).rotate_left(32) ^ name.as_void() as u64;
        let hash = crate::value::identity_hash(key);
        let sets = self.sets();
        let mask = sets.len() - 1;
        [&sets[hash & mask], &sets[(hash >> DISPATCH_SETS.trailing_zeros()) & mask]]
    }

    pub(crate) fn get(&self, scope: *mut c_void, name: crate::symbol_object::SymbolRef, version: u64) -> Option<TableMethod> {
        if self.version.get() != version {
            return None;
        }
        // Only a full set can spill to the second choice. Slots stay
        // occupied until a version change clears both sets together.
        for set in self.choices(scope, name) {
            for slot in set {
                let entry = slot.get()?;
                if entry.scope.as_void() == scope && entry.name == name {
                    return Some(entry.found);
                }
            }
        }
        None
    }

    pub(crate) fn store(
        &self,
        lock: &crate::gc::GcLock,
        scope: crate::module_object::ModuleRef,
        name: crate::symbol_object::SymbolRef,
        version: u64,
        found: TableMethod,
    ) {
        self.prepare(lock, version);
        // Insert on a miss only, keeping the lock-free hit path read-only.
        self.insert(lock, DispatchEntry { scope, name, found });
    }

    fn prepare(&self, _lock: &crate::gc::GcLock, version: u64) {
        if self.version.get() != version {
            for slot in self.sets().iter().flatten() {
                slot.set(None);
            }
            if let Some(supers) = self.supers.get() {
                for slot in supers.iter() {
                    slot.set(None);
                }
            }
            self.version.set(version);
        }
    }

    // Grow on the first eviction. Only the active table is traced, so
    // move the warm entries under the same lock used for insertion.
    #[cold]
    #[inline(never)]
    fn grow(&self, lock: &crate::gc::GcLock) {
        self.full.get_or_init(|| Box::new([const { [const { Cell::new(None) }; DISPATCH_WAYS] }; DISPATCH_SETS]));
        for entry in self.small.iter().flatten().filter_map(Cell::take) {
            self.insert(lock, entry);
        }
    }

    fn insert(&self, lock: &crate::gc::GcLock, entry: DispatchEntry) {
        let [first, second] = self.choices(entry.scope.as_void(), entry.name);
        let set = if first[DISPATCH_WAYS - 1].get().is_none() {
            first
        } else if self.full.get().is_none() && second[DISPATCH_WAYS - 1].get().is_some() {
            self.grow(lock);
            return self.insert(lock, entry);
        } else {
            second
        };
        let mut entry = Some(entry);
        for slot in set {
            entry = slot.replace(entry);
            if entry.is_none() {
                break;
            }
        }
    }

    /// # Safety
    /// `visitor` belongs to the collector and the cache's owner is stopped
    /// or is the collecting thread.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        unsafe { self.constants.trace(visitor) };
        if let Some(supers) = self.supers.get() {
            for entry in supers.iter().filter_map(Cell::get) {
                unsafe {
                    nat_rust_visit_value(visitor, entry.scope.value());
                    nat_rust_visit_cell(visitor, entry.current.as_void());
                    nat_rust_visit_cell(visitor, entry.found.as_void());
                }
            }
        }
        for entry in self.sets().iter().flatten().filter_map(Cell::get) {
            unsafe {
                nat_rust_visit_value(visitor, entry.scope.value());
                nat_rust_visit_cell(visitor, crate::gc::cell_ptr(entry.found.method));
            }
        }
    }
}

impl MethodCache {
    pub(crate) fn new(version: u64) -> Self {
        Self { version, table: MethodTable::new(32) }
    }

    pub(crate) fn get(&self, version: u64, name: *mut c_void) -> Option<TableMethod> {
        if self.version != version {
            return None;
        }
        self.table.find(name).map(|entry| entry.value)
    }

    pub(crate) fn store(&mut self, version: u64, name: *mut c_void, value: TableMethod) {
        if self.version != version {
            self.table.clear();
            self.version = version;
        }
        self.table.insert(name, value).0.value = value;
    }

    /// # Safety
    ///
    /// `visitor` comes from the collector.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        unsafe { nat_rust_trace_method_table(&self.table, visitor) };
    }
}

/// # Safety
///
/// `visitor` comes from the collector.
pub(crate) unsafe fn nat_rust_trace_method_table(table: &MethodTable, visitor: *mut c_void) {
    for entry in table.entries() {
        let (name, method) = ((*entry).name, (*entry).value.method);
        unsafe { nat_rust_visit_cell(visitor, name) };
        unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(method)) };
    }
}

// The native Method cell supplies inline storage for these GC references.
pub(crate) struct MethodReferences {
    owner: *mut c_void,
    refinements: Option<Gc<ArrayObject>>,
    scope: Option<crate::lexical_scope::ScopeRef>,
    env: Option<crate::env::EnvRef>,
    original: Option<MethodRef>,
    bound_self: Option<Value>,
    // An alias keeps its original definition's place for super lookup.
    alias: bool,
}

const _: () = assert!(core::mem::size_of::<MethodReferences>() <= 64);
const _: () = assert!(core::mem::align_of::<MethodReferences>() <= 8);

/// # Safety
///
/// The visitor comes from the collector.
unsafe fn trace_method_references(references: &MethodReferences, visitor: *mut c_void) {
    let visit = |child| unsafe { nat_rust_visit_cell(visitor, child) };
    visit(references.owner);
    if let Some(active) = references.refinements {
        visit(active.as_ptr().cast());
    }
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
const NO_BLOCK: u8 = 9;

impl ParamDescriptor {
    fn name(&self) -> Option<&CStr> {
        // Compiled descriptors have a null name or a NUL-terminated name
        // stored alongside the table. Anonymous native descriptors use null.
        (!self.name.is_null()).then(|| unsafe { CStr::from_ptr(self.name) })
    }

    pub(crate) const ANONYMOUS_REQUIRED: Self = Self { kind: REQUIRED, name: core::ptr::null() };
    pub(crate) const ANONYMOUS_REST: Self = Self { kind: REST, name: core::ptr::null() };
    pub(crate) const TERMINATOR: Self = Self { kind: END, name: core::ptr::null() };
}

/// # Safety
///
/// The table ends with END and remains readable, including its non-null
/// NUL-terminated names, for the lifetime of the iterator and its items.
unsafe fn descriptors<'a>(mut cursor: *const ParamDescriptor) -> impl Iterator<Item = &'a ParamDescriptor> + Clone {
    core::iter::from_fn(move || {
        let descriptor = unsafe { &*cursor };
        if descriptor.kind == END {
            return None;
        }
        cursor = cursor.wrapping_add(1);
        Some(descriptor)
    })
}

fn check_method_arity<'a>(
    env: crate::env::EnvRef,
    parameters: impl Iterator<Item = &'a ParamDescriptor> + Clone,
    positional: usize,
    total: usize,
) -> RubyResult<()> {
    let mut min = 0usize;
    let mut max = 0usize;
    let mut rest = false;
    let mut keywords = false;
    for parameter in parameters.clone() {
        match parameter.kind {
            REQUIRED => {
                min = min.wrapping_add(1);
                max = max.wrapping_add(1);
            }
            OPTIONAL => max = max.wrapping_add(1),
            REST => rest = true,
            REQUIRED_KEYWORD | KEYWORD | KEYWORD_REST | NO_KEYWORDS => keywords = true,
            _ => {}
        }
    }
    let count = if keywords { positional } else { total };
    let max = if rest { usize::MAX } else { max };
    if nat_rust_argc_matches(count, min, max) {
        return Ok(());
    }
    let names: alloc::vec::Vec<_> = parameters.filter(|p| p.kind == REQUIRED_KEYWORD).map(ParamDescriptor::name).collect();
    crate::args::check_argc(env, count, min, max, names.len(), &|index| {
        let bytes = names[index].map_or(&[][..], CStr::to_bytes);
        crate::string_object::string_from_slice(bytes, crate::string_object::utf8_encoding())
    })
}

pub(crate) fn nat_rust_root_method(mut method: MethodRef) -> MethodRef {
    while let Some(original) = nat_rust_original_method(method) {
        method = original;
    }
    method
}

pub(crate) fn resolve_super(lookup: &mut SuperLookup, current: MethodRef) -> RubyResult<Option<MethodRef>> {
    // A refinement lives outside the receiver's ancestor chain. Ruby 4.0
    // resumes at its target, skipping other activations at the call site.
    let owner = crate::module_object::ModuleRef::expect_ptr(method_owner(current));
    if let Some(target) = owner.refined_target() {
        let name = nat_rust_method_symbol(nat_rust_root_method(current))?;
        lookup.name = name.to_bits() as *mut c_void;
        return Ok(crate::module_object::nat_rust_module_lookup_method(target.value(), name).map(|(method, _)| method));
    }
    let global = crate::global_env::global_env();
    let key = (lookup.class as u64).rotate_left(32) ^ current.as_void() as u64;
    let index = crate::value::identity_hash(key) & (SUPER_SLOTS - 1);
    let cached = crate::thread_object::with_dispatch_cache(|cache| {
        let entry = cache.supers.get()?[index].get()?;
        (entry.current == current && entry.scope.as_void() == lookup.class && cache.version.get() == global.method_cache_version())
            .then_some(entry.found)
    });
    if let Some(Some(method)) = cached {
        return Ok(Some(method));
    }

    let lock = crate::gc::GcLock::new();
    let original = nat_rust_root_method(current);
    let mut anchor_found = false;
    // As in MRI, super from an alias continues after the original
    // definition, and super from a copied method continues after the
    // installed copy. Both use the original method's name.
    let alias = nat_rust_method_is_alias(current);
    let (first, second) = if alias { (original, current) } else { (current, original) };
    let mut found = lookup_super(&lock, lookup, original, first, &mut anchor_found)?;
    // The preferred anchor can be absent from the receiver's ancestors, as
    // with a body copied onto another object. Then try the other one.
    if !anchor_found && original != current {
        found = lookup_super(&lock, lookup, original, second, &mut anchor_found)?;
    }
    // A module method bound to an unrelated object sits immediately before
    // its receiver's normal lookup chain, without an entry in that chain.
    if !anchor_found && crate::object::type_of(owner.value()) == crate::object::MODULE {
        let start = crate::module_object::ModuleRef::expect_ptr(lookup.class);
        if !crate::module_object::ancestors_include(Some(start), owner) {
            let name = crate::symbol_object::SymbolRef::expect_ptr(lookup.name);
            found = crate::module_object::lookup_method(&lock, start, name, None, &mut false).and_then(|entry| entry.method);
        }
    }
    if let Some(found) = found {
        crate::thread_object::with_dispatch_cache(|cache| {
            cache.prepare(&lock, global.method_cache_version());
            let supers = cache.supers.get_or_init(|| Box::new([const { Cell::new(None) }; SUPER_SLOTS]));
            let scope = crate::module_object::ModuleRef::expect_ptr(lookup.class);
            supers[index].set(Some(SuperEntry { scope, current, found }));
        });
    }
    Ok(found)
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub(crate) enum MethodAccess {
    Private = 0,
    Protected,
    Undefined,
}

/// # Safety
///
/// A non-null table must contain valid descriptors ending in END. Non-null
/// names are live C strings. The result array and output slots must be live.
pub(crate) unsafe fn nat_rust_method_parameters(
    parameters: *const ParamDescriptor,
    arity: c_int,
    as_proc: bool,
    array: Gc<ArrayObject>,
) -> RubyResult<()> {
    let required = if as_proc { c"opt" } else { c"req" };
    if parameters.is_null() {
        if arity < 0 {
            return push_parameter(array, c"rest", None);
        }
        for _ in 0..arity {
            push_parameter(array, required, None)?;
        }
        return Ok(());
    }

    for descriptor in unsafe { descriptors(parameters) } {
        let kind = match descriptor.kind {
            REQUIRED => required,
            OPTIONAL => c"opt",
            REST => c"rest",
            REQUIRED_KEYWORD => c"keyreq",
            KEYWORD => c"key",
            KEYWORD_REST => c"keyrest",
            NO_KEYWORDS => c"nokey",
            BLOCK => c"block",
            NO_BLOCK => c"noblock",
            _ => continue,
        };
        push_parameter(array, kind, descriptor.name())?;
    }
    Ok(())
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
    name: crate::symbol_object::SymbolRef,
    references: MethodReferences,
    function: *const c_void,
    checked_function: Option<CheckedMethodFn>,
    arity: core::ffi::c_int,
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

// A block created from a bound Method can have the builtin entry point
// but invoke it with a different receiver.
pub(crate) fn unbound_native_entry(method: MethodRef) -> Option<*const c_void> {
    let data = unsafe { &*method_data(method) };
    if data.references.bound_self.is_some() {
        return None;
    }
    data.checked_function.map(|function| function as *const c_void)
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
fn allocate_method(owner: crate::module_object::ModuleRef, name: crate::symbol_object::SymbolRef) -> MethodRef {
    let cell = crate::gc::nat_rust_heap_allocate(METHOD_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    let empty = crate::string_buffer::StringBuffer::new;
    unsafe {
        cell.write(<MethodCell as crate::gc::CellType>::KIND);
        core::ptr::addr_of_mut!((*cell.cast::<MethodCell>()).data).write(MethodData {
            name,
            references: MethodReferences {
                owner: owner.as_void(),
                refinements: None,
                scope: None,
                env: None,
                original: None,
                bound_self: None,
                alias: false,
            },
            function: core::ptr::null(),
            checked_function: None,
            arity: 0,
            file: empty(),
            line: 0,
            has_line: false,
            ruby2_keywords: core::sync::atomic::AtomicBool::new(false),
            parameters: core::ptr::null(),
        });
    }
    unsafe { MethodRef::new_unchecked(cell.cast()) }
}

/// Frees a Method's file. Its name is an interned Symbol.
///
/// # Safety
///
/// `data` must be a Method's payload, not used again afterwards.
pub(crate) unsafe fn nat_rust_drop_method_strings(data: *mut MethodData) {
    unsafe {
        (*data).file.release();
    }
}

const _: () = assert!(!core::mem::needs_drop::<MethodReferences>());
// Keep Method cells in the 256-byte GC size class.
const _: () = assert!(METHOD_SIZE <= 256);

fn method_data(method: MethodRef) -> *mut MethodData {
    unsafe { core::ptr::addr_of_mut!((*method.as_ptr()).data) }
}

/// The lexical scope the method was defined in.
pub(crate) fn method_lexical_scope(method: MethodRef) -> Option<crate::lexical_scope::ScopeRef> {
    unsafe { (*method_data(method)).references.scope }
}

/// The method's source file (NUL-terminated, or null when it has none) and
/// line.
pub(crate) fn method_source_range(method: MethodRef) -> Option<&'static crate::env::SourceRange> {
    let closure = unsafe { (*method_data(method)).references.env }?;
    crate::env::source_range(closure)
}

pub(crate) fn method_location(method: MethodRef) -> (*const c_char, usize) {
    let data = unsafe { &*method_data(method) };
    (data.file.as_ptr().cast(), if data.has_line { data.line } else { 0 })
}

pub(crate) fn nat_rust_method_descriptors(method: MethodRef) -> *const ParamDescriptor {
    unsafe { (*method_data(method)).parameters.cast() }
}

pub(crate) fn nat_rust_mark_method_alias(method: MethodRef) {
    unsafe { (*method_data(method)).references.alias = true };
}

fn nat_rust_method_is_alias(method: MethodRef) -> bool {
    unsafe { (*method_data(method)).references.alias }
}

fn nat_rust_original_method(method: MethodRef) -> Option<MethodRef> {
    unsafe { (*method_data(method)).references.original }
}

/// Appends [kind] or [kind, name] to a parameters Array.
fn push_parameter(array: Gc<ArrayObject>, kind: &CStr, name: Option<&CStr>) -> RubyResult<()> {
    let symbol = |text: &CStr| crate::symbol_object::intern_symbol(text.to_bytes(), crate::string_object::utf8_encoding());
    let (pair_handle, pair) = Gc::<ArrayObject>::create(2)?;
    let kind = symbol(kind)?;
    let name = name.map(symbol).transpose()?;
    let _lock = crate::gc::GcLock::new();
    pair_handle.push(kind);
    if let Some(name) = name {
        pair_handle.push(name);
    }
    array.push(pair);
    Ok(())
}

/// The method's arity, owner, and the method it aliases.
pub(crate) fn method_info(method: MethodRef) -> (i32, Value, Option<MethodRef>) {
    let data = unsafe { &*method_data(method) };
    (data.arity, Value::from_bits(data.references.owner as u64), data.references.original)
}

/// The method's name as a Symbol.
pub(crate) fn nat_rust_method_symbol(method: MethodRef) -> RubyResult<Value> {
    Ok(unsafe { (*method_data(method)).name.value() })
}

/// Method#name (0), #original_name (1), or source file (otherwise; nil
/// when there is none) as a UTF-8 String.
pub(crate) fn nat_rust_method_text(method: MethodRef, kind: u8) -> RubyResult<Value> {
    let bytes = match kind {
        0 => method_name(method),
        1 => method_name(nat_rust_root_method(method)),
        _ => {
            let file = unsafe { &(*method_data(method)).file };
            if !file.is_allocated() {
                return Ok(Value::NIL);
            }
            file.as_slice()
        }
    };
    let result = crate::string_object::string_from_slice(bytes, crate::string_object::utf8_encoding());
    core::hint::black_box(method);
    result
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
    let owner = unsafe { (*method_data(method)).references.owner };
    let class = crate::object::type_of(Value::from_bits(owner as u64)) == crate::object::CLASS;
    *is_class = class;
    *is_singleton = class && crate::module_object::nat_rust_cvar_singleton_scope(owner);
    owner
}

/// The bytes of the method's name.
pub(crate) fn method_name(method: MethodRef) -> &'static [u8] {
    unsafe { (*method_data(method)).name.name() }
}

/// Traces a Method cell's references.
///
/// # Safety
///
/// `method` must be a live Method cell and the outcome slots writable.
pub(crate) unsafe fn trace_method_cell(method: MethodRef, visitor: *mut c_void) {
    unsafe { trace_method_references(&(*method_data(method)).references, visitor) }
}

/// Releases a Method cell's references and strings.
///
/// # Safety
///
/// `method` must be a Method cell that is being destroyed.
pub(crate) unsafe fn drop_method_cell(method: MethodRef) {
    unsafe {
        nat_rust_drop_method_strings(method_data(method));
    }
}

fn set_buffer_slice(buffer: &mut crate::string_buffer::StringBuffer, bytes: &[u8]) {
    if buffer.set_slice(bytes).is_err() {
        crate::abort();
    }
}

/// A Method that runs `block`'s body as `name` in `owner`, closing over a
/// copy of the block's environment.
pub(crate) fn method_from_block(
    name: crate::symbol_object::SymbolRef,
    owner: crate::module_object::ModuleRef,
    block: crate::block::BlockRef,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let parts = crate::block::block_method_parts(block);
    let method = allocate_method(owner, name);
    let data = unsafe { &mut *method_data(method) };
    data.arity = parts.arity;
    data.parameters = parts.parameters;
    data.checked_function = parts.checked_function;
    data.references.refinements = crate::env::refinements(parts.env);
    data.references.scope = crate::env::env_lexical_scope(parts.env);
    data.references.bound_self = parts.from_method.then_some(parts.receiver);
    let closure = crate::env::nat_rust_copy_env(parts.env);
    let data = unsafe { &mut *method_data(method) };
    data.references.env = Some(closure);
    let (file, line) = crate::env::env_file_line(parts.env);
    if !file.is_null() {
        set_buffer_slice(&mut data.file, unsafe { core::ffi::CStr::from_ptr(file) }.to_bytes());
        data.line = line;
        data.has_line = true;
    }
    method
}

pub(crate) fn import_method(
    owner: crate::module_object::ModuleRef,
    name: crate::symbol_object::SymbolRef,
    source: MethodRef,
    env: crate::env::EnvRef,
) -> Option<MethodRef> {
    // Compiled Ruby methods carry the closure created by llvm_block.
    unsafe { (*method_data(source)).references.env }?;
    let copy = method_from_other(name, owner, source);
    unsafe { (*method_data(copy)).references.refinements = crate::env::refinements(env) };
    Some(copy)
}

/// A copy of `other` named `name` and owned by `owner`, sharing its closure.
pub(crate) fn method_from_other(
    name: crate::symbol_object::SymbolRef,
    owner: crate::module_object::ModuleRef,
    other: MethodRef,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let method = allocate_method(owner, name);
    let data = unsafe { &mut *method_data(method) };
    let source = unsafe { &*method_data(other) };
    data.function = source.function;
    data.checked_function = source.checked_function;
    data.arity = source.arity;
    if source.file.is_allocated() {
        set_buffer_slice(&mut data.file, source.file.as_slice());
    }
    data.line = source.line;
    data.has_line = source.has_line;
    data.parameters = source.parameters;
    let references = &mut data.references;
    references.refinements = source.references.refinements;
    references.scope = source.references.scope;
    references.env = source.references.env;
    references.bound_self = source.references.bound_self;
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
    file: *const core::ffi::c_char,
    line: usize,
    parameters: *const c_void,
) -> MethodRef {
    let _lock = crate::gc::GcLock::new();
    let method = allocate_method(owner, name);
    let data = unsafe { &mut *method_data(method) };
    data.function = function;
    data.checked_function = checked_function;
    data.arity = arity;
    if !file.is_null() {
        set_buffer_slice(&mut data.file, unsafe { core::ffi::CStr::from_ptr(file) }.to_bytes());
    }
    if line != 0 {
        data.line = line;
        data.has_line = true;
    }
    data.parameters = parameters;
    data.references.scope = scope;
    method
}

pub(crate) type CheckedMethodFn =
    unsafe extern "C" fn(crate::env::EnvRef, Value, *mut c_void, Option<crate::block::BlockRef>, &mut u64) -> Status;

pub(crate) fn mark_ruby2_keywords(method: MethodRef) -> Result<(), &'static [u8]> {
    let root = nat_rust_root_method(method);
    let data = unsafe { &*method_data(root) };
    if data.parameters.is_null() {
        return Err(b"method not defined in Ruby");
    }
    let mut rest = false;
    for parameter in unsafe { descriptors(data.parameters.cast()) } {
        match parameter.kind {
            REQUIRED_KEYWORD | KEYWORD | KEYWORD_REST | NO_KEYWORDS => {
                return Err(b"method accepts keywords or post arguments or method does not accept argument splat");
            }
            REQUIRED if rest => {
                return Err(b"method accepts keywords or post arguments or method does not accept argument splat");
            }
            REST => rest = true,
            _ => {}
        }
    }
    if !rest {
        return Err(b"method accepts keywords or post arguments or method does not accept argument splat");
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

pub(crate) fn check_block_argument(env: crate::env::EnvRef, parameters: *const ParamDescriptor) -> RubyResult<()> {
    if !parameters.is_null() && unsafe { descriptors(parameters) }.any(|parameter| parameter.kind == NO_BLOCK) {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"no block accepted");
    }
    Ok(())
}

/// Run the method in a fresh frame and pass its checked status and
/// payload directly to the caller, including nonlocal Ruby exits.
pub(crate) fn nat_rust_invoke_bound_method(
    env: crate::env::EnvRef,
    receiver: Value,
    method: MethodRef,
    incoming: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    payload: &mut u64,
) -> Status {
    let data = unsafe { &*method_data(method) };
    let references = &data.references;
    if block.is_some() {
        if let Err(exit) = check_block_argument(env, data.parameters.cast()) {
            return crate::write_value_outcome(Err(exit), payload);
        }
    }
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
    let active = marked_args.as_ref().unwrap_or(incoming);
    if references.env.is_some() && !data.parameters.is_null() {
        let (_, total, has_keywords) = active.window();
        let positional = total.wrapping_sub(usize::from(has_keywords));
        let parameters = unsafe { descriptors(data.parameters.cast()) };
        if let Err(exit) = check_method_arity(env, parameters, positional, total) {
            return crate::write_value_outcome(Err(exit), payload);
        }
    }
    let args = active.as_ptr().cast_mut();
    let (file, line) = crate::env::env_file_line(env);
    let receiver = references.bound_self.unwrap_or(receiver);
    let mut frame = crate::env::StackEnv::method_frame(references.env, Some(env), method, receiver, references.scope, block, file, line);
    crate::env::set_refinements(frame.as_env(), references.refinements);
    let calling_block = block.filter(|&block| crate::block::block_calling_env(block).is_none());
    if let Some(block) = calling_block {
        crate::block::set_block_calling_env(block, Some(env));
    }
    let status = if let Some(function) = data.checked_function {
        unsafe { function(frame.as_env(), receiver, args, block, payload) }
    } else {
        missing_checked_entry()
    };
    if let Some(block) = calling_block {
        crate::block::set_block_calling_env(block, None);
    }
    status
}

/// The module or class that owns `method`.
pub(crate) fn method_owner(method: MethodRef) -> *mut c_void {
    unsafe { (*method_data(method)).references.owner }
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
    lock: &crate::gc::GcLock,
    lookup: &mut SuperLookup,
    original: MethodRef,
    anchor: MethodRef,
    anchor_found: &mut bool,
) -> RubyResult<Option<MethodRef>> {
    if lookup.name.is_null() {
        lookup.name = nat_rust_method_symbol(original)?.to_bits() as *mut c_void;
    }
    let anchor_name = nat_rust_method_symbol(anchor)?.to_bits() as *mut c_void;
    Ok(crate::module_object::find_method_after(lock, lookup.class, lookup.name, anchor_name, anchor, anchor_found))
}
