use crate::{
    array_object::ArrayHandle,
    global_variable_info::{read_info, update_info},
    instance_variables::{allocate, SymbolTable},
    nat_rust_append_symbol, nat_rust_visit_cell, read_outcome, write_value_outcome, RubyResult,
    Status, Value,
};
use core::ffi::c_void;
use core::ptr::null_mut;

pub(crate) mod loaded_files;

// GlobalEnv owns the table and holds the collector lock across access.
// Aliases share one info cell owned by the Ruby heap.
pub(crate) type GlobalVariables = SymbolTable<*mut c_void>;

extern "C" {
    fn free(address: *mut c_void);
    fn nat_rust_create_global_info(
        name: *mut c_void, value: Value, present: bool, readonly: bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_global_info(
    table: *const GlobalVariables, name: *mut c_void,
) -> *mut c_void {
    let Some(table) = (unsafe { table.as_ref() }) else { return null_mut() };
    let entry = table.find(name);
    if entry.is_null() { null_mut() } else { unsafe { (*entry).value } }
}

unsafe fn store_info(slot: *mut *mut GlobalVariables, name: *mut c_void, info: *mut c_void) {
    let mut table = unsafe { *slot };
    if table.is_null() {
        table = allocate(GlobalVariables::new(16));
        unsafe { *slot = table };
    }
    let (entry, _) = unsafe { (*table).insert(name, info) };
    unsafe { (*entry).value = info };
}

fn create_info(
    name: *mut c_void, value: Value, present: bool, readonly: bool, native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_create_global_info(name, value, present, readonly, native_exception, &mut detail)
    };
    Ok(read_outcome(status, detail)? as *mut c_void)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_global(
    table: *const GlobalVariables, env: *mut c_void, name: *mut c_void, defined: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let info = unsafe { nat_rust_global_info(table, name) };
    let outcome = unsafe { read_info(env, info, native_exception) }.map(|value| {
        if defined { Value::from_bool(value.is_some()) } else { value.unwrap_or(Value::NIL) }
    });
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_write_global(
    slot: *mut *mut GlobalVariables, env: *mut c_void, name: *mut c_void, value: Value,
    present: bool, readonly: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let info = unsafe { nat_rust_global_info(*slot, name) };
        if info.is_null() {
            let info = create_info(name, value, present, readonly, native_exception)?;
            unsafe { store_info(slot, name, info) };
        } else {
            unsafe { update_info(env, name, info, present.then_some(value), readonly, native_exception) }?;
        }
        Ok(if present { value } else { Value::NIL })
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_alias_global(
    slot: *mut *mut GlobalVariables, env: *mut c_void, new_name: *mut c_void, old_name: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut info = unsafe { nat_rust_global_info(*slot, old_name) };
        if info.is_null() {
            info = create_info(old_name, Value::NIL, true, false, native_exception)?;
            unsafe { store_info(slot, old_name, info) };
        }
        unsafe { store_info(slot, new_name, info) };
        Ok(unsafe { read_info(env, info, native_exception) }?.unwrap_or(Value::NIL))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_list_globals(
    table: *const GlobalVariables, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let capacity = unsafe { table.as_ref() }.map_or(0, GlobalVariables::len);
        let (_, result) = ArrayHandle::create(capacity, native_exception)?;
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = unsafe { (*entry).name };
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_append_symbol(result.to_bits() as *mut c_void, name, native_exception, &mut detail)
                };
                read_outcome(status, detail)?;
            }
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_globals(
    table: *const GlobalVariables, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome: RubyResult<u64> = (|| {
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = unsafe { (*entry).name };
                let info = unsafe { (*entry).value };
                let mut detail = 0;
                let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, &mut detail) };
                read_outcome(status, detail)?;
                let status = unsafe { nat_rust_visit_cell(visitor, info, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
        }
        Ok(0)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_globals(table: *mut GlobalVariables) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

/// GlobalEnv's fields: the cell header, then this. C++ (global_env.hpp)
/// mirrors it as `GlobalEnv::Data`.
#[repr(C)]
pub(crate) struct GlobalEnvData {
    pub(crate) global_variables: *mut c_void,
    // Array, BasicObject, Binding, Class, Complex, Float, Hash, Integer,
    // Module, Object, Random, Rational, Regexp, String, Symbol, Time.
    pub(crate) classes: [*mut c_void; 16],
    pub(crate) main_obj: *mut c_void,
    pub(crate) main_env: *mut c_void,
    pub(crate) files: *mut c_void,
    pub(crate) method_cache_version: core::ffi::c_int,
    pub(crate) rescued: bool,
    pub(crate) verbose: bool,
    pub(crate) top_level_method_visibility: core::ffi::c_int,
}

const GLOBAL_ENV_KIND: u8 = 5;
const GLOBAL_ENV_DATA_OFFSET: usize = 8;
const GLOBAL_ENV_SIZE: usize = GLOBAL_ENV_DATA_OFFSET + core::mem::size_of::<GlobalEnvData>();
const _: () = assert!(core::mem::size_of::<GlobalEnvData>() == 176);

static mut GLOBAL_ENV: *mut c_void = null_mut();

/// The GlobalEnv cell, allocated on first use with every field empty and the
/// top-level visibility private.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_global_env() -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let existing = unsafe { core::ptr::addr_of!(GLOBAL_ENV).read() };
    if !existing.is_null() {
        return existing;
    }
    let cell = unsafe { nat_rust_heap_allocate(GLOBAL_ENV_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe {
        cell.write(GLOBAL_ENV_KIND);
        cell.wrapping_add(GLOBAL_ENV_DATA_OFFSET).cast::<GlobalEnvData>().write(GlobalEnvData {
            global_variables: null_mut(),
            classes: [null_mut(); 16],
            main_obj: null_mut(),
            main_env: null_mut(),
            files: null_mut(),
            method_cache_version: 0,
            rescued: false,
            verbose: false,
            top_level_method_visibility: 0,
        });
        core::ptr::addr_of_mut!(GLOBAL_ENV).write(cell.cast());
    }
    cell.cast()
}

pub(crate) fn global_env_data() -> *mut GlobalEnvData {
    unsafe { nat_rust_global_env() }.cast::<u8>().wrapping_add(GLOBAL_ENV_DATA_OFFSET).cast()
}

pub(crate) fn set_rescued(rescued: bool) {
    unsafe { (*global_env_data()).rescued = rescued };
}

/// Traces the GlobalEnv cell: once caches, globals, loaded files, literal
/// strings, the builtin classes, and the main object and environment.
///
/// # Safety
///
/// `cell` must be the live GlobalEnv cell and the outcome slots writable.
pub(crate) unsafe fn trace_global_env(cell: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*cell.cast::<u8>().wrapping_add(GLOBAL_ENV_DATA_OFFSET).cast::<GlobalEnvData>() };
    let outcome = (|| {
        let mut detail = 0;
        crate::read_outcome(unsafe { crate::once_cache::nat_rust_trace_once_roots(visitor, native_exception, &mut detail) }, detail)?;
        crate::read_outcome(unsafe { nat_rust_visit_globals(data.global_variables.cast(), visitor, native_exception, &mut detail) }, detail)?;
        crate::read_outcome(unsafe { loaded_files::nat_rust_visit_loaded_files(data.files.cast(), visitor, native_exception, &mut detail) }, detail)?;
        crate::read_outcome(unsafe { crate::string_object::nat_rust_trace_literal_strings(visitor, native_exception, &mut detail) }, detail)?;
        let mut index = 0;
        while let Some(&class) = data.classes.get(index) {
            crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, class, native_exception, &mut detail) }, detail)?;
            index = index.wrapping_add(1);
        }
        crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, data.main_obj, native_exception, &mut detail) }, detail)?;
        crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, data.main_env, native_exception, &mut detail) }, detail)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

/// Releases the GlobalEnv cell's global variable and loaded file tables.
///
/// # Safety
///
/// `cell` must be the GlobalEnv cell being destroyed.
pub(crate) unsafe fn drop_global_env(cell: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(GLOBAL_ENV_DATA_OFFSET).cast::<GlobalEnvData>();
    unsafe {
        nat_rust_drop_globals((*data).global_variables.cast());
        loaded_files::nat_rust_drop_loaded_files((*data).files.cast());
    }
}

// Raises NameError unless `name` is a global variable name.
fn validate_global_name(env: *mut c_void, name: Value, native_exception: *mut c_void) -> RubyResult<()> {
    use crate::errors::Part;
    if crate::symbol_object::is_global_variable_name(name) {
        return Ok(());
    }
    crate::errors::raise_name_error(
        env, name, &[Part::Text(b"`"), crate::symbol_object::name_part(name), Part::Text(b"' is not allowed as a global variable name")], native_exception,
    )
}

/// The global variable `name`.
pub(crate) fn read_global_variable(env: *mut c_void, name: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name, native_exception)?;
    let table = unsafe { (*global_env_data()).global_variables };
    let mut detail = 0;
    let status = unsafe { nat_rust_read_global(table.cast(), env, name.to_bits() as *mut c_void, false, native_exception, &mut detail) };
    crate::read_value_outcome(status, detail)
}

/// Whether `defined?` reports the global variable `name`.
pub(crate) fn global_variable_defined(env: *mut c_void, name: Value, native_exception: *mut c_void) -> RubyResult<bool> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name, native_exception)?;
    let table = unsafe { (*global_env_data()).global_variables };
    let mut detail = 0;
    let status = unsafe { nat_rust_read_global(table.cast(), env, name.to_bits() as *mut c_void, true, native_exception, &mut detail) };
    Ok(crate::read_value_outcome(status, detail)?.is_truthy())
}

/// Makes `new_name` another name for the global variable `old_name`.
pub(crate) fn alias_global_variable(env: *mut c_void, new_name: Value, old_name: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    let mut detail = 0;
    let status = unsafe {
        nat_rust_alias_global(slot.cast(), env, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void, native_exception, &mut detail)
    };
    crate::read_value_outcome(status, detail)
}

/// Assigns the global variable `name`.
pub(crate) fn write_global_variable(env: *mut c_void, name: Value, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name, native_exception)?;
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    let mut detail = 0;
    let status = unsafe { nat_rust_write_global(slot.cast(), env, name.to_bits() as *mut c_void, value, true, false, native_exception, &mut detail) };
    crate::read_value_outcome(status, detail)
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
pub(crate) const WRITE_HOOK_STRING_OR_NIL: u8 = 1;
pub(crate) const WRITE_HOOK_DEPRECATED_STRING: u8 = 2;
pub(crate) const WRITE_HOOK_DEPRECATED: u8 = 3;
pub(crate) const WRITE_HOOK_TO_INTEGER: u8 = 4;
pub(crate) const WRITE_HOOK_LAST_MATCH: u8 = 5;
pub(crate) const WRITE_HOOK_STDOUT: u8 = 6;
pub(crate) const WRITE_HOOK_VERBOSE: u8 = 7;
pub(crate) const WRITE_HOOK_EXCEPTION_BACKTRACE: u8 = 8;

fn store_global(env: *mut c_void, name: Value, value: Value, present: bool, readonly: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    let mut detail = 0;
    let status = unsafe { nat_rust_write_global(slot.cast(), env, name.to_bits() as *mut c_void, value, present, readonly, native_exception, &mut detail) };
    crate::read_value_outcome(status, detail)
}

/// Defines a global that Ruby code can read but not assign.
pub(crate) fn define_readonly_global(env: *mut c_void, name: Value, value: Value, native_exception: *mut c_void) -> RubyResult<()> {
    store_global(env, name, value, true, true, native_exception).map(|_| ())
}

fn global_info(name: Value) -> *mut c_void {
    unsafe { nat_rust_global_info((*global_env_data()).global_variables.cast(), name.to_bits() as *mut c_void) }
}

/// Computes the global's value with a read hook, defining the global (with
/// no value) first if needed.
pub(crate) fn install_read_hook(env: *mut c_void, name: Value, readonly: bool, tag: u8, native_exception: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    let mut info = global_info(name);
    if info.is_null() {
        store_global(env, name, Value::NIL, false, readonly, native_exception)?;
        info = global_info(name);
    }
    unsafe { crate::global_variable_info::install_read_hook(info, tag) };
    Ok(())
}

/// Filters assignments to an existing, assignable global through a write
/// hook.
pub(crate) fn install_write_hook(env: *mut c_void, name: Value, tag: u8, native_exception: *mut c_void) -> RubyResult<()> {
    use crate::errors::{raise, Part};
    let _lock = crate::gc::GcLock::new();
    let info = global_info(name);
    if info.is_null() {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to undefined global variable "), Part::Inspect(name)], native_exception);
    }
    if unsafe { crate::global_variable_info::is_readonly(info) } {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to readonly global variable "), Part::Inspect(name)], native_exception);
    }
    unsafe { crate::global_variable_info::install_write_hook(info, tag) };
    Ok(())
}
