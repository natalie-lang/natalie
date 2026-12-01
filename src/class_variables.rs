use crate::{
    instance_variables::{allocate, SymbolTable},
    nat_rust_visit_cell, nat_rust_visit_value, Status, Value,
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
    pub(crate) fn new() -> Self {
        Self { table: SymbolTable::new(16), order: Vec::new() }
    }

    pub(crate) fn get(&self, name: *mut c_void) -> Option<Value> {
        self.table.find(name).map(|entry| entry.value)
    }

    pub(crate) fn set(&mut self, name: *mut c_void, value: Value) {
        let (entry, inserted) = self.table.insert(name, value);
        entry.value = value;
        if inserted {
            self.order.push(name);
        }
    }

    pub(crate) fn remove(&mut self, name: *mut c_void) -> Option<Value> {
        let entry = self.table.unlink(name)?;
        self.order.retain(|&ordered| ordered != name);
        Some(entry.value)
    }

    /// The names in insertion order.
    pub(crate) fn names(&self) -> Vec<*mut c_void> {
        self.ordered().map(|(name, _)| name).collect()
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
