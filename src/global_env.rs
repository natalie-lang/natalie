use crate::{
    array_object::ArrayHandle, instance_variables::{allocate, SymbolTable}, nat_rust_append_symbol,
    nat_rust_visit_cell, read_outcome, read_value_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;
use core::ptr::null_mut;

// GlobalEnv owns the table and holds the collector lock across access.
// Aliases share one info cell owned by the Ruby heap.
pub(crate) type GlobalVariables = SymbolTable<*mut c_void>;

extern "C" {
    fn free(address: *mut c_void);
    fn nat_rust_create_global_info(
        name: *mut c_void, value: Value, present: bool, readonly: bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_read_global_info(
        env: *mut c_void, info: *mut c_void, present: *mut bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_update_global_info(
        env: *mut c_void, name: *mut c_void, info: *mut c_void, value: Value, present: bool,
        readonly: bool, native_exception: *mut c_void, payload: *mut u64,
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

fn read_info(
    env: *mut c_void, info: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    if info.is_null() {
        return Ok(None);
    }
    let mut present = false;
    let mut detail = 0;
    let status = unsafe { nat_rust_read_global_info(env, info, &mut present, native_exception, &mut detail) };
    let value = read_value_outcome(status, detail)?;
    Ok(present.then_some(value))
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_read_global(
    table: *const GlobalVariables, env: *mut c_void, name: *mut c_void, defined: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let info = unsafe { nat_rust_global_info(table, name) };
    let outcome = read_info(env, info, native_exception).map(|value| {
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
            let mut detail = 0;
            let status = unsafe {
                nat_rust_update_global_info(env, name, info, value, present, readonly, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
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
        Ok(read_info(env, info, native_exception)?.unwrap_or(Value::NIL))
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
