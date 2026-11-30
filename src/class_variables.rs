use crate::{
    instance_variables::{allocate, SymbolTable},
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, Status, Value,
};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null_mut;

extern "C" {
    fn free(address: *mut c_void);
}

// Buckets find values by symbol identity; `order` keeps insertion order for
// reflection.
#[derive(Clone)]
pub(crate) struct ClassVariables {
    table: SymbolTable<Value>,
    order: Vec<*mut c_void>,
}

impl ClassVariables {
    fn new() -> Self {
        Self { table: SymbolTable::new(16), order: Vec::new() }
    }

    fn set(&mut self, name: *mut c_void, value: Value) {
        let (entry, inserted) = self.table.insert(name, value);
        entry.value = value;
        if inserted {
            self.order.push(name);
        }
    }

    fn remove(&mut self, name: *mut c_void) -> Option<Value> {
        let entry = self.table.unlink(name)?;
        self.order.retain(|&ordered| ordered != name);
        Some(entry.value)
    }

    // The variables in insertion order.
    fn ordered(&self) -> impl Iterator<Item = (*mut c_void, Value)> + '_ {
        self.order.iter().filter_map(|&name| self.table.find(name).map(|entry| (name, entry.value)))
    }
}

// Native module owners serialize access under the collector lock. An
// unallocated table is null, and included nodes borrow the owner's table.
pub(crate) unsafe fn nat_rust_cvar_table_drop(table: *mut ClassVariables) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

pub(crate) unsafe fn nat_rust_cvar_table_copy(
    source: *const ClassVariables,
) -> *mut ClassVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    allocate(source.clone())
}

pub(crate) unsafe fn get(
    table: *const ClassVariables,
    name: *mut c_void,
) -> Option<Value> {
    let table = unsafe { table.as_ref() }?;
    table.table.find(name).map(|entry| entry.value)
}

pub(crate) unsafe fn set(
    owner: *mut *mut ClassVariables,
    name: *mut c_void,
    value: Value,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(ClassVariables::new())) };
    }
    unsafe { (*owner.read()).set(name, value) };
}

pub(crate) unsafe fn remove(
    table: *mut ClassVariables,
    name: *mut c_void,
) -> Option<Value> {
    unsafe { table.as_mut() }?.remove(name)
}

pub(crate) unsafe fn append_names(
    table: *const ClassVariables,
    array: *mut c_void,
    mut seen: Option<&mut SymbolTable<()>>,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for (name, _) in table.ordered() {
        if seen.as_mut().is_none_or(|seen| seen.insert(name, ()).1) {
            let status = unsafe { nat_rust_append_symbol(array, name, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
    }
    Status::Ok
}

pub(crate) unsafe fn nat_rust_trace_cvars(
    table: *const ClassVariables,
    visitor: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for (name, value) in table.ordered() {
        let status = unsafe { nat_rust_visit_cell(visitor, name, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_value(visitor, value, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}
