use crate::{
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome,
    read_value_outcome, value::identity_hash, write_value_outcome, Status, Value,
};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
    fn nat_rust_ivar_receiver(receiver: Value) -> *mut c_void;
    fn nat_rust_coerce_ivar_name(
        env: *mut c_void,
        name: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_check_ivar_mutable(
        env: *mut c_void,
        receiver: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_access_reflected_ivar(
        env: *mut c_void,
        receiver: *mut c_void,
        name: *mut c_void,
        value: Value,
        operation: IvarOperation,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

// Keep the tags in sync with the native reflection bridge.
#[allow(dead_code)] // The native binding constructs these tags.
#[repr(u32)]
pub(crate) enum IvarOperation {
    Defined,
    Get,
    Set,
    Remove,
    List,
}

/// # Safety
///
/// The environment and values must remain live across callbacks. Both outcome
/// slots must be writable, and the operation must match the native enum.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_reflect_ivar(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    value: Value,
    operation: IvarOperation,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let coerce_name = || {
            let mut result = 0;
            let status = unsafe { nat_rust_coerce_ivar_name(env, name, native_exception, &mut result) };
            read_outcome(status, result).map(|name| name as *mut c_void)
        };
        let (object, symbol) = match operation {
            IvarOperation::Defined => {
                let object = unsafe { nat_rust_ivar_receiver(receiver) };
                if object.is_null() {
                    return Ok(Value::from_bool(false));
                }
                (object, coerce_name()?)
            }
            IvarOperation::Get => {
                let symbol = coerce_name()?;
                let object = unsafe { nat_rust_ivar_receiver(receiver) };
                if object.is_null() {
                    return Ok(Value::NIL);
                }
                (object, symbol)
            }
            IvarOperation::Set | IvarOperation::Remove => {
                let symbol = coerce_name()?;
                let mut result = 0;
                let status = unsafe {
                    nat_rust_check_ivar_mutable(env, receiver, native_exception, &mut result)
                };
                (read_outcome(status, result)? as *mut c_void, symbol)
            }
            IvarOperation::List => (unsafe { nat_rust_ivar_receiver(receiver) }, null_mut()),
        };
        let mut result = 0;
        let status = unsafe {
            nat_rust_access_reflected_ivar(
                env, object, symbol, value, operation, native_exception, &mut result,
            )
        };
        read_value_outcome(status, result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

struct Entry {
    name: *mut c_void,
    value: Value,
    hash: usize,
    next: *mut Entry,
}

const MAX_BUCKETS: usize = (isize::MAX as usize) / size_of::<*mut Entry>();

// The object owns an opaque table pointer and serializes access with the GC lock.
pub(crate) struct InstanceVariables {
    buckets: *mut *mut Entry,
    capacity: usize,
    len: usize,
}

fn allocate<T>(value: T) -> *mut T {
    let address = unsafe { malloc(size_of::<T>()) }.cast::<T>();
    if address.is_null() {
        unsafe { abort() };
    }
    unsafe { address.write(value) };
    address
}

impl InstanceVariables {
    fn new(capacity: usize) -> Self {
        let buckets = unsafe { calloc(capacity, size_of::<*mut Entry>()) }.cast::<*mut Entry>();
        if buckets.is_null() {
            unsafe { abort() };
        }
        Self { buckets, capacity, len: 0 }
    }

    unsafe fn slot(&self, name: *mut c_void, hash: usize) -> *mut *mut Entry {
        let mut slot = unsafe { self.buckets.add(hash & self.capacity.wrapping_sub(1)) };
        loop {
            let entry = unsafe { slot.read() };
            if entry.is_null() || unsafe { (*entry).name == name } {
                return slot;
            }
            slot = unsafe { &raw mut (*entry).next };
        }
    }

    fn at_least_load_percent(&self, percent: usize) -> bool {
        (self.len as u128).wrapping_mul(100)
            >= (self.capacity as u128).wrapping_mul(percent as u128)
    }

    fn entries(&self) -> Entries {
        Entries {
            buckets: self.buckets,
            capacity: self.capacity,
            index: 0,
            next: null_mut(),
        }
    }

    fn rehash(&mut self) {
        let target = self.len.max(4).wrapping_mul(2).wrapping_add(1);
        if target > MAX_BUCKETS {
            unsafe { abort() };
        }
        let mut capacity = 16usize;
        while capacity < target {
            capacity = capacity.wrapping_mul(2);
        }
        if capacity == self.capacity {
            return;
        }
        let mut replacement = Self::new(capacity);
        for entry in self.entries() {
            // Append to each new chain in scan order, as in the original table.
            unsafe {
                (*entry).next = null_mut();
                replacement.slot((*entry).name, (*entry).hash).write(entry);
            }
        }
        replacement.len = self.len;
        unsafe { free(self.buckets.cast()) };
        *self = replacement;
    }
}

struct Entries {
    buckets: *const *mut Entry,
    capacity: usize,
    index: usize,
    next: *mut Entry,
}

impl Iterator for Entries {
    type Item = *mut Entry;

    fn next(&mut self) -> Option<Self::Item> {
        while self.next.is_null() {
            if self.index == self.capacity {
                return None;
            }
            self.next = unsafe { self.buckets.add(self.index).read() };
            self.index = self.index.wrapping_add(1);
        }
        let entry = self.next;
        self.next = unsafe { (*entry).next };
        Some(entry)
    }
}

// A null table denotes an object that has never stored any instance variables.
// The native owner holds the GC lock for access and gives drop exclusive access.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_drop(table: *mut InstanceVariables) {
    if let Some(table_ref) = unsafe { table.as_ref() } {
        for entry in table_ref.entries() {
            unsafe { free(entry.cast()) };
        }
        unsafe {
            free(table_ref.buckets.cast());
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_copy(
    source: *const InstanceVariables,
) -> *mut InstanceVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    let mut copy = InstanceVariables::new(source.capacity);
    let mut index = 0;
    while index < source.capacity {
        let mut entry = unsafe { source.buckets.add(index).read() };
        let mut destination = unsafe { copy.buckets.add(index) };
        while !entry.is_null() {
            let original = unsafe { &*entry };
            let node = allocate(Entry {
                name: original.name,
                value: original.value,
                hash: original.hash,
                next: null_mut(),
            });
            unsafe { destination.write(node) };
            destination = unsafe { &raw mut (*node).next };
            entry = original.next;
        }
        index = index.wrapping_add(1);
    }
    copy.len = source.len;
    allocate(copy)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_get(
    table: *const InstanceVariables,
    name: *mut c_void,
    value: *mut Value,
) -> bool {
    let Some(table) = (unsafe { table.as_ref() }) else { return false };
    let entry = unsafe { table.slot(name, identity_hash(name as u64)).read() };
    if entry.is_null() {
        return false;
    }
    if !value.is_null() {
        unsafe { value.write((*entry).value) };
    }
    true
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_set(
    owner: *mut *mut InstanceVariables,
    name: *mut c_void,
    value: Value,
) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(InstanceVariables::new(32))) };
    }
    let table = unsafe { &mut *owner.read() };
    if table.at_least_load_percent(76) {
        table.rehash();
    }
    let hash = identity_hash(name as u64);
    let slot = unsafe { table.slot(name, hash) };
    let entry = unsafe { slot.read() };
    if entry.is_null() {
        unsafe { slot.write(allocate(Entry { name, value, hash, next: null_mut() })) };
        table.len = table.len.wrapping_add(1);
    } else {
        unsafe { (*entry).value = value };
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_remove(
    table: *mut InstanceVariables,
    name: *mut c_void,
    value: *mut Value,
) -> bool {
    let Some(table) = (unsafe { table.as_mut() }) else { return false };
    let slot = unsafe { table.slot(name, identity_hash(name as u64)) };
    let entry = unsafe { slot.read() };
    if entry.is_null() {
        return false;
    }
    unsafe {
        value.write((*entry).value);
        slot.write((*entry).next);
        free(entry.cast());
    }
    table.len = table.len.wrapping_sub(1);
    if !table.at_least_load_percent(25) {
        table.rehash();
    }
    true
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_size(table: *const InstanceVariables) -> usize {
    unsafe { table.as_ref() }.map_or(0, |table| table.len)
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_append_names(
    table: *const InstanceVariables,
    array: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let name = unsafe { (*entry).name };
        let status = unsafe { nat_rust_append_symbol(array, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_ivars(
    table: *const InstanceVariables,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, value) = unsafe { ((*entry).name, (*entry).value) };
        let status = unsafe { nat_rust_visit_cell(visitor, name, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
    Status::Ok
}
