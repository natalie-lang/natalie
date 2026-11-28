use crate::{
    array_object::ArrayHandle, nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome,
    read_value_outcome, value::identity_hash, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
}

// Keep the tags in sync with rust_runtime.hpp.
#[allow(dead_code)] // The native binding constructs these tags.
#[repr(u32)]
pub(crate) enum IvarOperation {
    Defined,
    Get,
    Set,
    Remove,
    List,
}

unsafe fn mutable_ivar_receiver(
    env: *mut c_void, receiver: Value, native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let mut result = 0;
    let status = unsafe { nat_rust_check_ivar_mutable(env, receiver, native_exception, &mut result) };
    read_outcome(status, result).map(|object| object as *mut c_void)
}

unsafe fn access_ivar(
    env: *mut c_void, object: *mut c_void, name: *mut c_void, value: Value,
    operation: IvarOperation, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe { nat_rust_access_ivar(env, object, name, value, operation, native_exception, &mut result) };
    read_value_outcome(status, result)
}

/// Read or write an ivar using a symbol already resolved by the caller.
///
/// # Safety
///
/// The environment, receiver, symbol, and written value must remain live.
pub(crate) unsafe fn access_named_ivar(
    env: *mut c_void, receiver: Value, name: *mut c_void, write: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if let Some(value) = write {
        let object = unsafe { mutable_ivar_receiver(env, receiver, native_exception) }?;
        return unsafe { access_ivar(env, object, name, value, IvarOperation::Set, native_exception) };
    }
    let object = unsafe { nat_rust_ivar_receiver(receiver) };
    if object.is_null() {
        return Ok(Value::NIL);
    }
    unsafe { access_ivar(env, object, name, Value::NIL, IvarOperation::Get, native_exception) }
}

/// # Safety
///
/// The environment, receiver, interned name, and value must remain live. The
/// compiler supplies a get, set, or defined operation and writable outcomes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_access_compiled_ivar(
    env: *mut c_void, receiver: Value, name: *mut c_void, value: Value, operation: IvarOperation,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = match operation {
        IvarOperation::Get => unsafe { access_named_ivar(env, receiver, name, None, native_exception) },
        IvarOperation::Set => unsafe { access_named_ivar(env, receiver, name, Some(value), native_exception) }
            .map(|_| Value::NIL),
        IvarOperation::Defined => {
            let object = unsafe { nat_rust_ivar_receiver(receiver) };
            if object.is_null() {
                Ok(Value::from_bool(false))
            } else {
                unsafe { access_ivar(env, object, name, Value::NIL, operation, native_exception) }
            }
        }
        IvarOperation::Remove | IvarOperation::List => unsafe { abort() },
    };
    unsafe { write_value_outcome(outcome, payload) }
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
                return unsafe { access_named_ivar(env, receiver, symbol, None, native_exception) };
            }
            IvarOperation::Set => {
                let symbol = coerce_name()?;
                return unsafe { access_named_ivar(env, receiver, symbol, Some(value), native_exception) };
            }
            IvarOperation::Remove => {
                let symbol = coerce_name()?;
                (unsafe { mutable_ivar_receiver(env, receiver, native_exception) }?, symbol)
            }
            IvarOperation::List => (unsafe { nat_rust_ivar_receiver(receiver) }, null_mut()),
        };
        unsafe { access_ivar(env, object, symbol, value, operation, native_exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) struct Entry<T> {
    pub(crate) name: *mut c_void,
    pub(crate) value: T,
    hash: usize,
    next: *mut Entry<T>,
}

const MAX_BUCKETS: usize = (isize::MAX as usize) / size_of::<*mut c_void>();

// The object owns an opaque table pointer and serializes access with the GC lock.
pub(crate) struct SymbolTable<T: Copy> {
    buckets: *mut *mut Entry<T>,
    capacity: usize,
    len: usize,
}

pub(crate) type InstanceVariables = SymbolTable<Value>;

pub(crate) fn allocate<T>(value: T) -> *mut T {
    let address = unsafe { malloc(size_of::<T>()) }.cast::<T>();
    if address.is_null() {
        unsafe { abort() };
    }
    unsafe { address.write(value) };
    address
}

impl<T: Copy> SymbolTable<T> {
    pub(crate) fn new(capacity: usize) -> Self {
        let buckets = unsafe { calloc(capacity, size_of::<*mut Entry<T>>()) }.cast::<*mut Entry<T>>();
        if buckets.is_null() {
            unsafe { abort() };
        }
        Self { buckets, capacity, len: 0 }
    }

    unsafe fn slot(&self, name: *mut c_void, hash: usize) -> *mut *mut Entry<T> {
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

    pub(crate) fn entries(&self) -> Entries<T> {
        Entries {
            buckets: self.buckets,
            capacity: self.capacity,
            index: 0,
            next: null_mut(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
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
        let old_buckets = self.buckets;
        self.buckets = replacement.buckets;
        self.capacity = capacity;
        // The old buckets still point at entries now owned by the new table.
        replacement.buckets = old_buckets;
        replacement.capacity = 0;
    }

    pub(crate) fn find(&self, name: *mut c_void) -> *mut Entry<T> {
        unsafe { self.slot(name, identity_hash(name as u64)).read() }
    }

    pub(crate) fn copy(&self) -> Self {
        let mut copy = Self::new(self.capacity);
        let mut index = 0;
        while index < self.capacity {
            let mut entry = unsafe { self.buckets.add(index).read() };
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
        copy.len = self.len;
        copy
    }

    // Rehashing moves bucket links and preserves entry addresses.
    pub(crate) fn insert(&mut self, name: *mut c_void, value: T) -> (*mut Entry<T>, bool) {
        if self.at_least_load_percent(76) {
            self.rehash();
        }
        let hash = identity_hash(name as u64);
        let slot = unsafe { self.slot(name, hash) };
        let entry = unsafe { slot.read() };
        if !entry.is_null() {
            return (entry, false);
        }
        let entry = allocate(Entry { name, value, hash, next: null_mut() });
        unsafe { slot.write(entry) };
        self.len = self.len.wrapping_add(1);
        (entry, true)
    }

    pub(crate) fn unlink(&mut self, name: *mut c_void) -> *mut Entry<T> {
        let slot = unsafe { self.slot(name, identity_hash(name as u64)) };
        let entry = unsafe { slot.read() };
        if entry.is_null() {
            return null_mut();
        }
        unsafe { slot.write((*entry).next) };
        self.len = self.len.wrapping_sub(1);
        if !self.at_least_load_percent(25) {
            self.rehash();
        }
        entry
    }

    pub(crate) fn clear(&mut self) {
        self.free_entries();
        let mut index = 0;
        while index < self.capacity {
            unsafe { self.buckets.add(index).write(null_mut()) };
            index = index.wrapping_add(1);
        }
        self.len = 0;
    }

    fn free_entries(&self) {
        for entry in self.entries() {
            unsafe { free(entry.cast()) };
        }
    }
}

impl<T: Copy> Drop for SymbolTable<T> {
    fn drop(&mut self) {
        self.free_entries();
        unsafe { free(self.buckets.cast()) };
    }
}

pub(crate) struct Entries<T> {
    buckets: *const *mut Entry<T>,
    capacity: usize,
    index: usize,
    next: *mut Entry<T>,
}

impl<T> Iterator for Entries<T> {
    type Item = *mut Entry<T>;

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
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_copy(
    source: *const InstanceVariables,
) -> *mut InstanceVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    allocate(source.copy())
}

unsafe fn get_ivar(table: *const InstanceVariables, name: *mut c_void) -> Option<Value> {
    let table = unsafe { table.as_ref() }?;
    let entry = table.find(name);
    unsafe { entry.as_ref() }.map(|entry| entry.value)
}

unsafe fn set_ivar(owner: *mut *mut InstanceVariables, name: *mut c_void, value: Value) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(InstanceVariables::new(32))) };
    }
    let table = unsafe { &mut *owner.read() };
    let (entry, inserted) = table.insert(name, value);
    if !inserted {
        unsafe { (*entry).value = value };
    }
}

unsafe fn remove_ivar(table: *mut InstanceVariables, name: *mut c_void) -> Option<Value> {
    let table = unsafe { table.as_mut() }?;
    let entry = table.unlink(name);
    let value = unsafe { entry.as_ref() }?.value;
    unsafe { free(entry.cast()) };
    Some(value)
}

unsafe fn list_ivar_names(table: *const InstanceVariables, native_exception: *mut c_void) -> RubyResult<Value> {
    let table = unsafe { table.as_ref() };
    let (_, result) = ArrayHandle::create(table.map_or(0, |table| table.len), native_exception)?;
    if let Some(table) = table {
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
}

/// # Safety
///
/// The caller holds the GC lock and keeps the table owner and operands live.
/// The table slot may be null when listing on a receiver without ivars. The
/// caller validates names and mutability and supplies writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_access_ivar_table(
    env: *mut c_void, owner: *mut *mut InstanceVariables, name: *mut c_void, value: Value,
    operation: IvarOperation, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let table = if owner.is_null() { null_mut() } else { unsafe { owner.read() } };
    let outcome = match operation {
        IvarOperation::Defined => Ok(Value::from_bool(unsafe { get_ivar(table, name) }.is_some())),
        IvarOperation::Get => Ok(unsafe { get_ivar(table, name) }.unwrap_or(Value::NIL)),
        IvarOperation::Set => {
            unsafe { set_ivar(owner, name, value) };
            Ok(value)
        }
        IvarOperation::Remove => {
            if let Some(removed) = unsafe { remove_ivar(table, name) } {
                Ok(removed)
            } else {
                let mut detail = 0;
                let status = unsafe { raise_missing_ivar(env, name, native_exception, &mut detail) };
                read_value_outcome(status, detail)
            }
        }
        IvarOperation::List => unsafe { list_ivar_names(table, native_exception) },
    };
    unsafe { write_value_outcome(outcome, payload) }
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

unsafe fn raise_missing_ivar(env: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = {
        let name = Value::from_bits(name as u64);
        crate::errors::raise_name_error(env, name, &[Part::Text(b"instance variable "), Part::Display(name), Part::Text(b" not defined")], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// The object holding the receiver's instance variables, or null for values
// that can't have any.
unsafe fn nat_rust_ivar_receiver(receiver: Value) -> *mut c_void {
    if unsafe { crate::object::nat_rust_value_has_instance_variables(receiver) } { receiver.to_bits() as *mut c_void } else { core::ptr::null_mut() }
}

// An instance variable name: a Symbol or String that names one.
unsafe fn nat_rust_coerce_ivar_name(env: *mut c_void, name: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = crate::module_object::symbol_argument(env, name, native_exception)?;
        if !crate::symbol_object::is_instance_variable_name(symbol) {
            let reported = if unsafe { crate::object::is_string(name) } { name } else { symbol };
            return crate::errors::raise_name_error(
                env, reported, &[Part::Text(b"`"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")], native_exception,
            );
        }
        Ok(symbol.to_bits())
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_check_ivar_mutable(env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::assert_not_frozen(env, receiver, native_exception).map(|_| receiver.to_bits());
    unsafe { crate::write_outcome(outcome, payload) }
}

/// Reads, writes, removes, or lists instance variables of `receiver` (null
/// for values that can't have any), validating the name first.
///
/// # Safety
///
/// `receiver` (if not null) must be a live heap object and the outcome
/// slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_access_ivar(
    env: *mut c_void, mut receiver: *mut c_void, name: *mut c_void, value: Value, operation: IvarOperation, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    use crate::errors::Part;
    let _lock = crate::gc::GcLock::new();
    let outcome = (|| {
        let receiver_value = Value::from_bits(receiver as u64);
        if matches!(operation, IvarOperation::Set) {
            crate::assert_not_frozen(env, receiver_value, native_exception)?;
        }
        let symbol = Value::from_bits(name as u64);
        if !matches!(operation, IvarOperation::List) && !crate::symbol_object::is_instance_variable_name(symbol) {
            let parts = [Part::Text(b"'"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")];
            if matches!(operation, IvarOperation::Remove) {
                return crate::errors::raise(env, c"NameError", &parts, native_exception);
            }
            return crate::errors::raise_name_error(env, symbol, &parts, native_exception);
        }
        if matches!(operation, IvarOperation::List) && !receiver.is_null() && unsafe { crate::object::nat_rust_value_type(receiver_value) } == crate::object::FLOAT {
            receiver = core::ptr::null_mut();
        }
        Ok(())
    })();
    if let Err(exit) = outcome {
        return unsafe { crate::write_outcome(Err(exit), payload) };
    }
    let table = if receiver.is_null() { core::ptr::null_mut() } else { unsafe { crate::object::ivars_slot(receiver) } };
    unsafe { nat_rust_access_ivar_table(env, table, name, value, operation, native_exception, payload) }
}
