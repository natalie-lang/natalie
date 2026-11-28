use crate::{
    array_object::ArrayHandle, instance_variables::{allocate, SymbolTable},
    nat_rust_visit_cell, read_outcome, read_value_outcome, write_outcome, write_value_outcome,
    RubyResult, Status, Value,
};
use core::ffi::c_void;

// GlobalEnv owns the table and holds the GC lock around each operation.
type LoadedFiles = SymbolTable<()>;

extern "C" {
    fn free(address: *mut c_void);
    fn abort() -> !;
}

fn features(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<ArrayHandle> {
    let mut detail = 0;
    let status = unsafe { nat_rust_loaded_features(env, native_exception, &mut detail) };
    let value = read_value_outcome(status, detail)?;
    let Some(array) = ArrayHandle::from_value(value) else { unsafe { abort() } };
    Ok(array)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_begin_require(
    slot: *mut *mut LoadedFiles, env: *mut c_void, name: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let table = unsafe { *slot };
        if let Some(table) = unsafe { table.as_ref() } {
            if !table.find(name).is_null() {
                return Ok(Value::from_bool(false));
            }
        }

        let mut detail = 0;
        let status = unsafe { nat_rust_loaded_file_string(env, name, native_exception, &mut detail) };
        let path = read_value_outcome(status, detail)?;
        let array = features(env, native_exception)?;

        let mut table = unsafe { *slot };
        if table.is_null() {
            table = allocate(LoadedFiles::new(16));
            unsafe { *slot = table };
        }
        let (_, inserted) = unsafe { (*table).insert(name, ()) };
        if inserted {
            unsafe { array.push_locked(path) };
        }
        Ok(Value::from_bool(inserted))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cancel_require(
    table: *mut LoadedFiles, env: *mut c_void, name: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if let Some(table) = unsafe { table.as_mut() } {
            let entry = table.unlink(name);
            if !entry.is_null() {
                unsafe { free(entry.cast()) };
            }
        }
        let array = features(env, native_exception)?;
        unsafe { array.retain_locked(|entry| !nat_rust_loaded_file_matches(name, entry)) };
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_visit_loaded_files(
    table: *const LoadedFiles, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if let Some(table) = unsafe { table.as_ref() } {
            for entry in table.entries() {
                let name = unsafe { (*entry).name };
                let mut detail = 0;
                let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_loaded_files(table: *mut LoadedFiles) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

unsafe fn nat_rust_loaded_features(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(crate::read_global(env, c"$\"", native_exception), payload) }
}

unsafe fn nat_rust_loaded_file_string(_env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(crate::symbol_object::symbol_to_s(Value::from_bits(name as u64), native_exception), payload) }
}

// Whether a $" entry is a String spelled like the Symbol.
unsafe fn nat_rust_loaded_file_matches(name: *mut c_void, entry: Value) -> bool {
    if !unsafe { crate::object::is_string(entry) } {
        return false;
    }
    let mut length = 0;
    let bytes = unsafe { crate::symbol_object::nat_rust_symbol_bytes(name, &mut length) };
    let string = entry.to_bits() as *mut c_void;
    let entry_length = unsafe { crate::string_object::string_length_at(string) };
    entry_length == length && unsafe { memcmp(crate::string_object::string_bytes_address(string).cast(), bytes.cast(), length) } == 0
}

extern "C" {
    fn memcmp(left: *const c_void, right: *const c_void, length: usize) -> core::ffi::c_int;
}
