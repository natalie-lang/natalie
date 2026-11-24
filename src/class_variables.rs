use crate::{
    instance_variables::{allocate, Entry, SymbolTable},
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, Status, Value,
};
use core::ffi::c_void;
use core::ptr::null_mut;

extern "C" {
    fn free(address: *mut c_void);
}

type ClassVariableEntry = Entry<ClassVariable>;

#[derive(Clone, Copy)]
struct ClassVariable {
    value: Value,
    previous: *mut ClassVariableEntry,
    next: *mut ClassVariableEntry,
}

// Buckets find entries by symbol identity. Separate links preserve insertion
// order across rehashes and allow removals without scanning that order.
pub(crate) struct ClassVariables {
    table: SymbolTable<ClassVariable>,
    first: *mut ClassVariableEntry,
    last: *mut ClassVariableEntry,
}

impl ClassVariables {
    fn new() -> Self {
        Self {
            table: SymbolTable::new(16),
            first: null_mut(),
            last: null_mut(),
        }
    }

    fn set(&mut self, name: *mut c_void, value: Value) {
        let variable = ClassVariable { value, previous: self.last, next: null_mut() };
        let (entry, inserted) = self.table.insert(name, variable);
        if !inserted {
            unsafe { (*entry).value.value = value };
            return;
        }
        if self.last.is_null() {
            self.first = entry;
        } else {
            unsafe { (*self.last).value.next = entry };
        }
        self.last = entry;
    }

    fn remove(&mut self, name: *mut c_void) {
        let entry = self.table.unlink(name);
        if entry.is_null() {
            return;
        }
        let previous = unsafe { (*entry).value.previous };
        let next = unsafe { (*entry).value.next };
        if previous.is_null() {
            self.first = next;
        } else {
            unsafe { (*previous).value.next = next };
        }
        if next.is_null() {
            self.last = previous;
        } else {
            unsafe { (*next).value.previous = previous };
        }
        unsafe { free(entry.cast()) };
    }
}

// Native module owners serialize access under the collector lock. An
// unallocated table is null, and included nodes borrow the owner's table.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_table_drop(table: *mut ClassVariables) {
    if !table.is_null() {
        unsafe {
            table.read().table.free_entries();
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_table_copy(
    source: *const ClassVariables,
) -> *mut ClassVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    let mut copy = ClassVariables::new();
    let mut entry = source.first;
    while !entry.is_null() {
        let data = unsafe { &*entry };
        copy.set(data.name, data.value.value);
        entry = data.value.next;
    }
    allocate(copy)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_table_get(
    table: *const ClassVariables,
    name: *mut c_void,
    value: *mut Value,
) -> bool {
    let Some(table) = (unsafe { table.as_ref() }) else { return false };
    let entry = table.table.find(name);
    if entry.is_null() {
        return false;
    }
    unsafe { value.write((*entry).value.value) };
    true
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_table_set(
    owner: *mut *mut ClassVariables,
    name: *mut c_void,
    value: Value,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(ClassVariables::new())) };
    }
    unsafe { (*owner.read()).set(name, value) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_table_remove(
    table: *mut ClassVariables,
    name: *mut c_void,
) {
    if let Some(table) = unsafe { table.as_mut() } {
        table.remove(name);
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_cvar_append_names(
    table: *const ClassVariables,
    array: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    let mut entry = table.first;
    while !entry.is_null() {
        let (name, next) = unsafe { ((*entry).name, (*entry).value.next) };
        let status = unsafe { nat_rust_append_symbol(array, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        entry = next;
    }
    Status::Ok
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_cvars(
    table: *const ClassVariables,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    let mut entry = table.first;
    while !entry.is_null() {
        let (name, value, next) = unsafe { ((*entry).name, (*entry).value.value, (*entry).value.next) };
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        entry = next;
    }
    Status::Ok
}
