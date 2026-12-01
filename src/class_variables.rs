use crate::{
    instance_variables::{allocate, SymbolTable},
    nat_rust_visit_cell, nat_rust_visit_value, Value,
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

/// Native module owners serialize access under the collector lock. An
/// unallocated table is null, and included nodes borrow the owner's table.
///
/// # Safety
///
/// `table` is null or a table this module allocated that nothing uses
/// afterward.
pub(crate) unsafe fn nat_rust_cvar_table_drop(table: *mut ClassVariables) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

/// # Safety
///
/// `source` is null or points to a live table, and the caller holds the
/// collector lock.
pub(crate) unsafe fn nat_rust_cvar_table_copy(
    source: *const ClassVariables,
) -> *mut ClassVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    allocate(source.clone())
}

/// # Safety
///
/// `table` is null or points to a live table, and `visitor` comes from the
/// collector.
pub(crate) unsafe fn nat_rust_trace_cvars(
    table: *const ClassVariables,
    visitor: *mut c_void) {
    let Some(table) = (unsafe { table.as_ref() }) else { return };
    for (name, value) in table.ordered() {
        unsafe { nat_rust_visit_cell(visitor, name) };
        unsafe { nat_rust_visit_value(visitor, value) };
    }
}
