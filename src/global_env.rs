use crate::object::Gc;
use crate::{
    ArrayObject,
    global_variable_info::{read_info, update_info},
    instance_variables::{allocate, SymbolTable},
    nat_rust_append_symbol, nat_rust_visit_cell, read_outcome, RubyResult,
    Value,
};
use core::ffi::c_void;
use core::ptr::null_mut;

pub(crate) mod loaded_files;

// GlobalEnv owns the table and holds the collector lock across access.
// Aliases share one info cell owned by the Ruby heap.
pub(crate) type GlobalVariables = SymbolTable<crate::global_variable_info::GlobalRef>;

extern "C" {
    fn free(address: *mut c_void);
}

pub(crate) unsafe fn nat_rust_global_info(
    table: *const GlobalVariables, name: *mut c_void,
) -> Option<crate::global_variable_info::GlobalRef> {
    let table = unsafe { table.as_ref() }?;
    table.find(name).as_ref().map(|entry| entry.value)
}

unsafe fn store_info(slot: *mut *mut GlobalVariables, name: *mut c_void, info: crate::global_variable_info::GlobalRef) {
    let mut table = unsafe { *slot };
    if table.is_null() {
        table = allocate(GlobalVariables::new(16));
        unsafe { *slot = table };
    }
    let (entry, _) = unsafe { (*table).insert(name, info) };
    { (*entry).value = info };
}

fn create_info(
    name: *mut c_void, value: Value, present: bool, readonly: bool, ) -> RubyResult<crate::global_variable_info::GlobalRef> {
    Ok(crate::global_variable_info::allocate_global_info(name, value, present, readonly))
}

pub(crate) unsafe fn nat_rust_read_global(
    table: *const GlobalVariables, env: crate::env::EnvRef, name: *mut c_void, defined: bool) -> RubyResult<Value> {
    let info = unsafe { nat_rust_global_info(table, name) };
    let outcome = read_info(env, info).map(|value| {
        if defined { Value::from_bool(value.is_some()) } else { value.unwrap_or(Value::NIL) }
    });
    outcome
}

pub(crate) unsafe fn nat_rust_write_global(
    slot: *mut *mut GlobalVariables, env: crate::env::EnvRef, name: *mut c_void, value: Value,
    present: bool, readonly: bool) -> RubyResult<Value> {
    let outcome = (|| {
        let info = unsafe { nat_rust_global_info(*slot, name) };
        if let Some(info) = info {
            unsafe { update_info(env, name, info, present.then_some(value), readonly) }?;
        } else {
            let info = create_info(name, value, present, readonly)?;
            unsafe { store_info(slot, name, info) };
        }
        Ok(if present { value } else { Value::NIL })
    })();
    outcome
}

pub(crate) unsafe fn nat_rust_alias_global(
    slot: *mut *mut GlobalVariables, env: crate::env::EnvRef, new_name: *mut c_void, old_name: *mut c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let info = match unsafe { nat_rust_global_info(*slot, old_name) } {
            Some(info) => info,
            None => {
                let info = create_info(old_name, Value::NIL, true, false)?;
                unsafe { store_info(slot, old_name, info) };
                info
            }
        };
        unsafe { store_info(slot, new_name, info) };
        Ok(read_info(env, Some(info))?.unwrap_or(Value::NIL))
    })();
    outcome
}

pub(crate) unsafe fn nat_rust_list_globals(
    table: *const GlobalVariables) -> RubyResult<Value> {
    let outcome = (|| {
        let capacity = unsafe { table.as_ref() }.map_or(0, GlobalVariables::len);
        let (_, result) = Gc::<ArrayObject>::create(capacity)?;
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = (*entry).name;
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_append_symbol(result.to_bits() as *mut c_void, name, &mut detail)
                };
                read_outcome(status, detail)?;
            }
        }
        Ok(result)
    })();
    outcome
}

pub(crate) unsafe fn nat_rust_visit_globals(
    table: *const GlobalVariables, visitor: *mut c_void) -> RubyResult<u64> {
    let outcome: RubyResult<u64> = (|| {
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = (*entry).name;
                let info = (*entry).value;
                let mut detail = 0;
                let status = unsafe { nat_rust_visit_cell(visitor, name, &mut detail) };
                read_outcome(status, detail)?;
                let status = unsafe { nat_rust_visit_cell(visitor, info.as_void(), &mut detail) };
                read_outcome(status, detail)?;
            }
        }
        Ok(0)
    })();
    outcome
}

pub(crate) unsafe fn nat_rust_drop_globals(table: *mut GlobalVariables) {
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
    pub(crate) main_env: Option<crate::env::EnvRef>,
    pub(crate) files: *mut c_void,
    pub(crate) method_cache_version: core::ffi::c_int,
    pub(crate) rescued: bool,
    pub(crate) verbose: bool,
    pub(crate) top_level_method_visibility: core::ffi::c_int,
}

const GLOBAL_ENV_KIND: u8 = 5;
#[repr(C)]
struct GlobalEnvCell {
    header: crate::gc::CellHeader,
    data: GlobalEnvData,
}

const _: () = assert!(core::mem::offset_of!(GlobalEnvCell, data) == 8);
const GLOBAL_ENV_SIZE: usize = core::mem::size_of::<GlobalEnvCell>();
const _: () = assert!(core::mem::size_of::<GlobalEnvData>() == 176);

static GLOBAL_ENV: core::sync::atomic::AtomicPtr<c_void> = core::sync::atomic::AtomicPtr::new(null_mut());

/// The GlobalEnv cell, allocated on first use with every field empty and the
/// top-level visibility private.
pub(crate) unsafe fn nat_rust_global_env() -> *mut c_void {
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
        cell.wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>().write(GlobalEnvData {
            global_variables: null_mut(),
            classes: [null_mut(); 16],
            main_obj: null_mut(),
            main_env: None,
            files: null_mut(),
            method_cache_version: 0,
            rescued: false,
            verbose: false,
            top_level_method_visibility: 0,
        });
    }
    GLOBAL_ENV.store(cell.cast(), core::sync::atomic::Ordering::Release);
    cell.cast()
}

pub(crate) fn global_env_data() -> *mut GlobalEnvData {
    unsafe { nat_rust_global_env() }.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast()
}

pub(crate) fn set_rescued(rescued: bool) {
    unsafe { (*global_env_data()).rescued = rescued };
}

/// Traces the GlobalEnv cell: once caches, globals, loaded files, literal
/// strings, the builtin classes, and the main object and environment.
///
/// # Safety
///
/// `cell` must be the live GlobalEnv cell.
pub(crate) unsafe fn trace_global_env(cell: *const c_void, visitor: *mut c_void) -> RubyResult<u64> {
    let data = unsafe { &*cell.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>() };
    let outcome = (|| {
        unsafe { crate::once_cache::nat_rust_trace_once_roots(visitor) }?;
        unsafe { nat_rust_visit_globals(data.global_variables.cast(), visitor) }?;
        unsafe { loaded_files::nat_rust_visit_loaded_files(data.files.cast(), visitor) }?;
        let mut detail = 0;
        unsafe { crate::string_object::nat_rust_trace_literal_strings(visitor) }?;
        let mut index = 0;
        while let Some(&class) = data.classes.get(index) {
            crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, class, &mut detail) }, detail)?;
            index = index.wrapping_add(1);
        }
        crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, data.main_obj, &mut detail) }, detail)?;
        crate::read_outcome(unsafe { crate::nat_rust_visit_cell(visitor, crate::gc::cell_ptr(data.main_env), &mut detail) }, detail)
    })();
    outcome
}

/// Releases the GlobalEnv cell's global variable and loaded file tables.
///
/// # Safety
///
/// `cell` must be the GlobalEnv cell being destroyed.
pub(crate) unsafe fn drop_global_env(cell: *mut c_void) {
    let data = cell.cast::<u8>().wrapping_add(core::mem::offset_of!(GlobalEnvCell, data)).cast::<GlobalEnvData>();
    unsafe {
        nat_rust_drop_globals((*data).global_variables.cast());
        loaded_files::nat_rust_drop_loaded_files((*data).files.cast());
    }
}

// Raises NameError unless `name` is a global variable name.
fn validate_global_name(env: crate::env::EnvRef, name: Value) -> RubyResult<()> {
    use crate::errors::Part;
    if crate::symbol_object::is_global_variable_name(name) {
        return Ok(());
    }
    crate::errors::raise_name_error(
        env, name, &[Part::Text(b"`"), crate::symbol_object::name_part(name), Part::Text(b"' is not allowed as a global variable name")],
    )
}

/// The global variable `name`.
pub(crate) fn read_global_variable(env: crate::env::EnvRef, name: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    let table = unsafe { (*global_env_data()).global_variables };
    unsafe { nat_rust_read_global(table.cast(), env, name.to_bits() as *mut c_void, false) }
}

/// Whether `defined?` reports the global variable `name`.
pub(crate) fn global_variable_defined(env: crate::env::EnvRef, name: Value) -> RubyResult<bool> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    let table = unsafe { (*global_env_data()).global_variables };
    Ok(unsafe { nat_rust_read_global(table.cast(), env, name.to_bits() as *mut c_void, true) }?.is_truthy())
}

/// Makes `new_name` another name for the global variable `old_name`.
pub(crate) fn alias_global_variable(env: crate::env::EnvRef, new_name: Value, old_name: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    unsafe { nat_rust_alias_global(slot.cast(), env, new_name.to_bits() as *mut c_void, old_name.to_bits() as *mut c_void) }
}

/// Assigns the global variable `name`.
pub(crate) fn write_global_variable(env: crate::env::EnvRef, name: Value, value: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    validate_global_name(env, name)?;
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    unsafe { nat_rust_write_global(slot.cast(), env, name.to_bits() as *mut c_void, value, true, false) }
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

fn store_global(env: crate::env::EnvRef, name: Value, value: Value, present: bool, readonly: bool) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let slot = unsafe { core::ptr::addr_of_mut!((*global_env_data()).global_variables) };
    unsafe { nat_rust_write_global(slot.cast(), env, name.to_bits() as *mut c_void, value, present, readonly) }
}

/// Defines a global that Ruby code can read but not assign.
pub(crate) fn define_readonly_global(env: crate::env::EnvRef, name: Value, value: Value) -> RubyResult<()> {
    store_global(env, name, value, true, true).map(|_| ())
}

fn global_info(name: Value) -> Option<crate::global_variable_info::GlobalRef> {
    unsafe { nat_rust_global_info((*global_env_data()).global_variables.cast(), name.to_bits() as *mut c_void) }
}

/// Computes the global's value with a read hook, defining the global (with
/// no value) first if needed.
pub(crate) fn install_read_hook(env: crate::env::EnvRef, name: Value, readonly: bool, tag: u8) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    if global_info(name).is_none() {
        store_global(env, name, Value::NIL, false, readonly)?;
    }
    let Some(info) = global_info(name) else { crate::abort() };
    crate::global_variable_info::install_read_hook(info, tag);
    Ok(())
}

/// Filters assignments to an existing, assignable global through a write
/// hook.
pub(crate) fn install_write_hook(env: crate::env::EnvRef, name: Value, tag: u8) -> RubyResult<()> {
    use crate::errors::{raise, Part};
    let _lock = crate::gc::GcLock::new();
    let Some(info) = global_info(name) else {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to undefined global variable "), Part::Inspect(name)]);
    };
    if crate::global_variable_info::is_readonly(info) {
        return raise(env, c"ScriptError", &[Part::Text(b"Trying to add a write hook to readonly global variable "), Part::Inspect(name)]);
    }
    crate::global_variable_info::install_write_hook(info, tag);
    Ok(())
}
