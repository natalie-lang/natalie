use crate::{
    nat_rust_visit_cell, nat_rust_visit_value, read_outcome, read_value_outcome, write_outcome,
    RubyResult, Status, Value,
};
use core::ffi::c_void;

struct GlobalVariableData {
    name: *mut c_void,
    value: Option<Value>,
    readonly: bool,
    read_hook: usize,
    write_hook: usize,
}

const _: () = assert!(core::mem::size_of::<GlobalVariableData>() <= 48);
const _: () = assert!(core::mem::align_of::<GlobalVariableData>() <= 8);

extern "C" {
    fn nat_rust_global_data(info: *mut c_void) -> *mut c_void;
    fn nat_rust_call_global_read_hook(
        env: *mut c_void, info: *mut c_void, hook: usize, present: *mut bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_call_global_write_hook(
        env: *mut c_void, info: *mut c_void, hook: usize, value: Value,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_raise_global_readonly(
        env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn abort() -> !;
}

// The native GlobalEnv holds the collector lock during reads, writes, and visits.
pub(crate) unsafe fn read_info(
    env: *mut c_void, info: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    if info.is_null() {
        return Ok(None);
    }
    let data = unsafe { nat_rust_global_data(info) }.cast::<GlobalVariableData>();
    let hook = unsafe { (*data).read_hook };
    if hook == 0 {
        return Ok(unsafe { (*data).value });
    }
    let mut present = false;
    let mut detail = 0;
    let status = unsafe {
        nat_rust_call_global_read_hook(env, info, hook, &mut present, native_exception, &mut detail)
    };
    let value = read_value_outcome(status, detail)?;
    Ok(present.then_some(value))
}

pub(crate) unsafe fn update_info(
    env: *mut c_void, name: *mut c_void, info: *mut c_void, value: Option<Value>, readonly: bool,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let data = unsafe { nat_rust_global_data(info) }.cast::<GlobalVariableData>();
    let existing_readonly = unsafe { (*data).readonly };
    if !readonly && existing_readonly {
        let mut detail = 0;
        let status = unsafe { nat_rust_raise_global_readonly(env, name, native_exception, &mut detail) };
        return read_outcome(status, detail).map(|_| ());
    }
    // Changing an existing writable global to read-only is an internal error.
    if readonly && !existing_readonly {
        unsafe { abort() };
    }
    let Some(value) = value else { return Ok(()) };
    let hook = unsafe { (*data).write_hook };
    if hook == 0 {
        unsafe { (*data).value = Some(value) };
    } else {
        let mut detail = 0;
        let status = unsafe {
            nat_rust_call_global_write_hook(env, info, hook, value, native_exception, &mut detail)
        };
        let value = read_value_outcome(status, detail)?;
        // The callback may run GC or change aliases. Keep using the cell
        // address across the callback rather than retaining its interior address.
        let data = unsafe { nat_rust_global_data(info) }.cast::<GlobalVariableData>();
        unsafe { (*data).value = Some(value) };
    }
    Ok(())
}

#[no_mangle]
unsafe extern "C" fn nat_rust_init_global_data(
    data: *mut GlobalVariableData, name: *mut c_void, value: Value, present: bool, readonly: bool,
) {
    unsafe {
        data.write(GlobalVariableData { name, value: present.then_some(value), readonly, read_hook: 0, write_hook: 0 })
    };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_global_name(data: *const GlobalVariableData) -> *mut c_void {
    unsafe { (*data).name }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_global_is_readonly(data: *const GlobalVariableData) -> bool {
    unsafe { (*data).readonly }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_global_stored_value(
    data: *const GlobalVariableData, value: *mut Value,
) -> bool {
    let Some(stored) = (unsafe { (*data).value }) else { return false };
    unsafe { value.write(stored) };
    true
}

#[no_mangle]
unsafe extern "C" fn nat_rust_cache_global_value(data: *mut GlobalVariableData, value: Value) {
    unsafe { (*data).value = Some(value) };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_install_global_read_hook(data: *mut GlobalVariableData, hook: usize) {
    unsafe { (*data).read_hook = hook };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_install_global_write_hook(data: *mut GlobalVariableData, hook: usize) {
    unsafe { (*data).write_hook = hook };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_visit_global_data(
    data: *const GlobalVariableData, visitor: *mut c_void, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let name = unsafe { (*data).name };
        let value = unsafe { (*data).value };
        let mut detail = 0;
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        if let Some(value) = value {
            let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}
