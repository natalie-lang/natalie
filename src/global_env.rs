use crate::object::{BuiltinClass, Gc};
use alloc::boxed::Box;

use crate::{
    global_variable_info::{read_info, update_info},
    instance_variables::SymbolTable,
    nat_rust_visit_cell, ArrayObject, RubyResult, Value,
};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{
    AtomicBool, AtomicI32, AtomicPtr, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

pub(crate) mod loaded_files;

// GlobalEnv owns the table and holds the collector lock across access.
// Aliases share one info cell owned by the Ruby heap.
pub(crate) type GlobalVariables = SymbolTable<crate::global_variable_info::GlobalRef>;

// The global variable `name`'s info, if it has one.
fn global_info(name: *mut c_void) -> Option<crate::global_variable_info::GlobalRef> {
    global_env().with_globals(|table| table.find(name).as_ref().map(|entry| entry.value))
}

fn store_info(name: *mut c_void, info: crate::global_variable_info::GlobalRef) {
    global_env().with_globals(|table| table.insert(name, info).0.value = info);
}

fn create_info(name: *mut c_void, value: Value, present: bool, readonly: bool) -> RubyResult<crate::global_variable_info::GlobalRef> {
    Ok(crate::global_variable_info::allocate_global_info(name, value, present, readonly))
}

fn read_global(env: crate::env::EnvRef, name: *mut c_void, defined: bool) -> RubyResult<Value> {
    read_info(env, global_info(name)).map(|value| if defined { Value::from_bool(value.is_some()) } else { value.unwrap_or(Value::NIL) })
}

fn write_global(env: crate::env::EnvRef, name: *mut c_void, value: Value, present: bool, readonly: bool) -> RubyResult<Value> {
    if let Some(info) = global_info(name) {
        update_info(env, name, info, present.then_some(value), readonly)?;
    } else {
        store_info(name, create_info(name, value, present, readonly)?);
    }
    Ok(if present { value } else { Value::NIL })
}

fn alias_global(env: crate::env::EnvRef, new_name: *mut c_void, old_name: *mut c_void) -> RubyResult<Value> {
    let info = match global_info(old_name) {
        Some(info) => info,
        None => {
            let info = create_info(old_name, Value::NIL, true, false)?;
            store_info(old_name, info);
            info
        }
    };
    store_info(new_name, info);
    Ok(read_info(env, Some(info))?.unwrap_or(Value::NIL))
}

/// The names of the global variables, as an Array of Symbols.
pub(crate) fn list_globals() -> RubyResult<Value> {
    let names: Vec<*mut c_void> = global_env().with_globals(|table| table.entries().map(|entry| entry.name).collect());
    let (handle, result) = Gc::<ArrayObject>::create(names.len())?;
    for name in names {
        handle.push(Value::from_bits(name as u64));
    }
    Ok(result)
}

/// # Safety
///
/// `table` is null or points to a live table, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_visit_globals(table: *const GlobalVariables, visitor: *mut c_void) {
    if let Some(table) = unsafe { table.as_ref() } {
        for entry in table.entries() {
            let name = (*entry).name;
            let info = (*entry).value;
            unsafe { nat_rust_visit_cell(visitor, name) };
            unsafe { nat_rust_visit_cell(visitor, info.as_void()) };
        }
    }
}

/// # Safety
///
/// `table` is null or a table this module allocated that nothing uses
/// afterward.
pub(crate) unsafe fn nat_rust_drop_globals(table: *mut GlobalVariables) {
    if !table.is_null() {
        unsafe {
            drop(Box::from_raw(table));
        }
    }
}

const CLASS_COUNT: usize = BuiltinClass::BacktraceLocation as usize + 1;

#[repr(C)]
// Every field is atomic: startup fills most of them before other threads
// exist, but readers on any thread may race with later writes. Relaxed
// loads compile to plain loads.
pub(crate) struct GlobalEnvData {
    global_variables: AtomicPtr<c_void>,
    classes: [AtomicPtr<c_void>; CLASS_COUNT],
    main_obj: AtomicPtr<c_void>,
    argv0: AtomicU64,
    main_env: AtomicPtr<c_void>,
    files: AtomicPtr<c_void>,
    method_cache_version: AtomicU64,
    rescued: AtomicBool,
    verbose: AtomicBool,
    top_level_method_visibility: AtomicI32,
}

impl GlobalEnvData {
    fn empty() -> Self {
        Self {
            global_variables: AtomicPtr::new(null_mut()),
            classes: [const { AtomicPtr::new(null_mut()) }; CLASS_COUNT],
            main_obj: AtomicPtr::new(null_mut()),
            argv0: AtomicU64::new(Value::NIL.to_bits()),
            main_env: AtomicPtr::new(null_mut()),
            files: AtomicPtr::new(null_mut()),
            method_cache_version: AtomicU64::new(0),
            rescued: AtomicBool::new(false),
            verbose: AtomicBool::new(false),
            top_level_method_visibility: AtomicI32::new(0),
        }
    }

    /// The builtin class at `index` (see `classes`), or null before startup
    /// sets it.
    pub(crate) fn class(&self, index: BuiltinClass) -> *mut c_void {
        self.classes.get(index as usize).map_or(null_mut(), |class| class.load(Relaxed))
    }

    pub(crate) fn set_class(&self, index: BuiltinClass, class: *mut c_void) {
        if let Some(slot) = self.classes.get(index as usize) {
            slot.store(class, Relaxed);
        }
    }

    pub(crate) fn argv0(&self) -> Value {
        Value::from_bits(self.argv0.load(Relaxed))
    }

    pub(crate) fn set_argv0(&self, value: Value) {
        self.argv0.store(value.to_bits(), Relaxed);
    }

    pub(crate) fn main_obj(&self) -> *mut c_void {
        self.main_obj.load(Relaxed)
    }

    pub(crate) fn set_main_obj(&self, main: *mut c_void) {
        self.main_obj.store(main, Relaxed);
    }

    pub(crate) fn main_env(&self) -> Option<crate::env::EnvRef> {
        let env = self.main_env.load(Relaxed);
        // Only `set_main_env` stores here, from a live EnvRef.
        (!env.is_null()).then(|| unsafe { crate::env::EnvRef::new_unchecked(env) })
    }

    pub(crate) fn set_main_env(&self, env: Option<crate::env::EnvRef>) {
        self.main_env.store(crate::gc::cell_ptr(env), Relaxed);
    }

    fn global_variables(&self) -> *mut c_void {
        self.global_variables.load(Relaxed)
    }

    // Lends the global variable table, created on first use, under the GC
    // lock. `change` must not allocate on the Ruby heap or run Ruby code.
    fn with_globals<R>(&self, change: impl FnOnce(&mut GlobalVariables) -> R) -> R {
        let _lock = crate::gc::GcLock::new();
        let mut table = self.global_variables.load(Relaxed).cast::<GlobalVariables>();
        if table.is_null() {
            table = Box::into_raw(Box::new(GlobalVariables::new(16)));
            self.global_variables.store(table.cast(), Relaxed);
        }
        change(unsafe { &mut *table })
    }

    fn files(&self) -> *mut c_void {
        self.files.load(Relaxed)
    }

    // Lends the loaded-file table, created on first use, under the GC lock.
    // `change` must not allocate on the Ruby heap or run Ruby code.
    pub(crate) fn with_files<R>(&self, change: impl FnOnce(&mut loaded_files::LoadedFiles) -> R) -> R {
        let _lock = crate::gc::GcLock::new();
        let mut table = self.files.load(Relaxed).cast::<loaded_files::LoadedFiles>();
        if table.is_null() {
            table = Box::into_raw(Box::new(loaded_files::LoadedFiles::new(16)));
            self.files.store(table.cast(), Relaxed);
        }
        change(unsafe { &mut *table })
    }

    pub(crate) fn method_cache_version(&self) -> u64 {
        self.method_cache_version.load(Acquire)
    }

    pub(crate) fn bump_method_cache_version(&self) {
        crate::integer_methods::invalidate_operators();
        self.method_cache_version.fetch_add(1, Release);
    }

    pub(crate) fn rescued(&self) -> bool {
        self.rescued.load(Relaxed)
    }

    pub(crate) fn set_rescued(&self, rescued: bool) {
        self.rescued.store(rescued, Relaxed);
    }

    pub(crate) fn verbose(&self) -> bool {
        self.verbose.load(Relaxed)
    }

    pub(crate) fn set_verbose(&self, verbose: bool) {
        self.verbose.store(verbose, Relaxed);
    }

    pub(crate) fn top_level_method_visibility(&self) -> core::ffi::c_int {
        self.top_level_method_visibility.load(Relaxed)
    }

    pub(crate) fn set_top_level_method_visibility(&self, visibility: core::ffi::c_int) {
        self.top_level_method_visibility.store(visibility, Relaxed);
    }
}

const GLOBAL_ENV_KIND: u8 = 5;
#[repr(C)]
struct GlobalEnvCell {
    header: crate::gc::CellHeader,
    data: GlobalEnvData,
}

const _: () = assert!(core::mem::offset_of!(GlobalEnvCell, data) == 8);
const GLOBAL_ENV_SIZE: usize = core::mem::size_of::<GlobalEnvCell>();
const _: () = assert!(core::mem::size_of::<GlobalEnvData>() == 56 + CLASS_COUNT * 8);

static GLOBAL_ENV: core::sync::atomic::AtomicPtr<c_void> = core::sync::atomic::AtomicPtr::new(null_mut());

/// The GlobalEnv cell, allocated on first use with every field empty and the
/// top-level visibility private.
pub(crate) fn nat_rust_global_env() -> *mut c_void {
    let existing = GLOBAL_ENV.load(core::sync::atomic::Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let cell = crate::gc::nat_rust_heap_allocate(GLOBAL_ENV_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(GLOBAL_ENV_KIND);
        cell.wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>().write(GlobalEnvData::empty());
    }
    GLOBAL_ENV.store(cell.cast(), core::sync::atomic::Ordering::Release);
    cell.cast()
}

/// The process's GlobalEnv. The cell is allocated on first use and never
/// freed, and its fields are atomics, so a shared reference is always valid.
pub(crate) fn global_env() -> &'static GlobalEnvData {
    let cell = nat_rust_global_env();
    unsafe { &*cell.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>() }
}

pub(crate) fn set_rescued(rescued: bool) {
    global_env().set_rescued(rescued);
}

/// Traces the GlobalEnv cell: once caches, globals, loaded files, literal
/// strings, the builtin classes, and the main object and environment.
///
/// # Safety
///
/// `cell` must be the live GlobalEnv cell.
pub(crate) unsafe fn trace_global_env(cell: *const c_void, visitor: *mut c_void) {
    let data = unsafe { &*cell.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>() };
    unsafe { crate::once_cache::nat_rust_trace_once_roots(visitor) };
    unsafe { crate::constant::trace_autoloads(visitor) };
    unsafe { nat_rust_visit_globals(data.global_variables().cast(), visitor) };
    unsafe { loaded_files::nat_rust_visit_loaded_files(data.files().cast(), visitor) };
    unsafe { crate::string_object::nat_rust_trace_literal_strings(visitor) };
    for class in &data.classes {
        unsafe { crate::nat_rust_visit_cell(visitor, class.load(Relaxed)) };
    }
    unsafe { crate::nat_rust_visit_value(visitor, data.argv0()) };
    unsafe { crate::nat_rust_visit_cell(visitor, data.main_obj()) };
    unsafe { crate::nat_rust_visit_cell(visitor, crate::gc::cell_ptr(data.main_env())) };
}

/// Releases the GlobalEnv cell's global variable and loaded file tables.
///
/// # Safety
///
/// `cell` must be the GlobalEnv cell being destroyed.
pub(crate) unsafe fn drop_global_env(cell: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>();
    unsafe {
        nat_rust_drop_globals((*data).global_variables().cast());
        loaded_files::nat_rust_drop_loaded_files((*data).files().cast());
    }
}

// Raises NameError unless `name` is a global variable name.
fn validate_global_name(env: crate::env::EnvRef, name: Value) -> RubyResult<()> {
    use crate::errors::Part;
    if crate::symbol_object::is_global_variable_name(name) {
        return Ok(());
    }
    crate::errors::raise_name_error(
        env,
        name,
        &[Part::Text(b"`"), crate::symbol_object::name_part(name), Part::Text(b"' is not allowed as a global variable name")],
    )
}

/// The global variable `name`.
pub(crate) fn read_global_variable(env: crate::env::EnvRef, name: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    read_global(env, name.to_bits() as *mut c_void, false)
}

/// Whether `defined?` reports the global variable `name`.
pub(crate) fn global_variable_defined(env: crate::env::EnvRef, name: Value) -> RubyResult<bool> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    Ok(read_global(env, name.to_bits() as *mut c_void, true)?.is_truthy())
}

/// Makes `new_name` another name for the global variable `old_name`.
pub(crate) fn alias_global_variable(env: crate::env::EnvRef, new_name: Value, old_name: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    alias_global(env, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void)
}

/// Assigns the global variable `name`.
pub(crate) fn write_global_variable(env: crate::env::EnvRef, name: Value, value: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    write_global(env, name.to_bits() as *mut c_void, value, true, false)
}

// Read and write hook tags, in ReadHook and WriteHook order.
pub(crate) const READ_HOOK_PROCESS_ID: u8 = 1;
pub(crate) const READ_HOOK_LAST_EXCEPTION: u8 = 2;
pub(crate) const READ_HOOK_EXCEPTION_BACKTRACE: u8 = 3;
pub(crate) const READ_HOOK_LAST_MATCH: u8 = 4;
pub(crate) const READ_HOOK_PRE_MATCH: u8 = 5;
pub(crate) const READ_HOOK_POST_MATCH: u8 = 6;
pub(crate) const READ_HOOK_LAST_CAPTURE: u8 = 7;
pub(crate) const READ_HOOK_WHOLE_MATCH: u8 = 8;
pub(crate) const READ_HOOK_LAST_PROCESS_STATUS: u8 = 9;
pub(crate) const WRITE_HOOK_STRING_OR_NIL: u8 = 1;
pub(crate) const WRITE_HOOK_DEPRECATED_STRING: u8 = 2;
pub(crate) const WRITE_HOOK_DEPRECATED: u8 = 3;
pub(crate) const WRITE_HOOK_TO_INTEGER: u8 = 4;
pub(crate) const WRITE_HOOK_LAST_MATCH: u8 = 5;
pub(crate) const WRITE_HOOK_STDOUT: u8 = 6;
pub(crate) const WRITE_HOOK_VERBOSE: u8 = 7;
pub(crate) const WRITE_HOOK_EXCEPTION_BACKTRACE: u8 = 8;

fn store_global(env: crate::env::EnvRef, name: Value, value: Value, present: bool, readonly: bool) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    write_global(env, name.to_bits() as *mut c_void, value, present, readonly)
}

/// Defines a global that Ruby code can read but not assign.
pub(crate) fn define_readonly_global(env: crate::env::EnvRef, name: Value, value: Value) -> RubyResult<()> {
    store_global(env, name, value, true, true).map(|_| ())
}

fn global_value_info(name: Value) -> Option<crate::global_variable_info::GlobalRef> {
    global_info(name.to_bits() as *mut c_void)
}

/// Computes the global's value with a read hook, defining the global (with
/// no value) first if needed.
pub(crate) fn install_read_hook(env: crate::env::EnvRef, name: Value, readonly: bool, tag: u8) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    if global_value_info(name).is_none() {
        store_global(env, name, Value::NIL, false, readonly)?;
    }
    let Some(info) = global_value_info(name) else { crate::abort() };
    crate::global_variable_info::install_read_hook(info, tag);
    Ok(())
}

/// Filters assignments to an existing, assignable global through a write
/// hook.
pub(crate) fn install_write_hook(env: crate::env::EnvRef, name: Value, tag: u8) -> RubyResult<()> {
    use crate::errors::{raise, Part};
    let _lock = crate::gc::GcLock::new();
    let Some(info) = global_value_info(name) else {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to undefined global variable "), Part::Inspect(name)]);
    };
    if crate::global_variable_info::is_readonly(info) {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to readonly global variable "), Part::Inspect(name)]);
    }
    crate::global_variable_info::install_write_hook(info, tag);
    Ok(())
}
