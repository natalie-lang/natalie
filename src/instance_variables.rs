use crate::object::Gc;
use crate::{
    ArrayObject, nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome,
    read_value_outcome, value::identity_hash, RubyResult, Status, Value,
};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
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

fn mutable_ivar_receiver(
    env: crate::env::EnvRef, receiver: Value, ) -> RubyResult<*mut c_void> {
    nat_rust_check_ivar_mutable(env, receiver).map(|object| object as *mut c_void)
}

unsafe fn access_ivar(
    env: crate::env::EnvRef, object: *mut c_void, name: *mut c_void, value: Value,
    operation: IvarOperation, ) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe { nat_rust_access_ivar(env, object, name, value, operation, &mut result) };
    read_value_outcome(status, result)
}

/// Read or write an ivar using a symbol already resolved by the caller.
///
/// # Safety
///
/// The environment, receiver, symbol, and written value must remain live.
pub(crate) unsafe fn access_named_ivar(
    env: crate::env::EnvRef, receiver: Value, name: *mut c_void, write: Option<Value>, ) -> RubyResult<Value> {
    if let Some(value) = write {
        let object = mutable_ivar_receiver(env, receiver)?;
        return unsafe { access_ivar(env, object, name, value, IvarOperation::Set) };
    }
    let object = nat_rust_ivar_receiver(receiver);
    if object.is_null() {
        return Ok(Value::NIL);
    }
    unsafe { access_ivar(env, object, name, Value::NIL, IvarOperation::Get) }
}

/// # Safety
///
/// The environment, receiver, interned name, and value must remain live. The
/// compiler supplies a get, set, or defined operation.
pub(crate) unsafe fn nat_rust_access_compiled_ivar(
    env: crate::env::EnvRef, receiver: Value, name: *mut c_void, value: Value, operation: IvarOperation) -> RubyResult<Value> {
    let outcome = match operation {
        IvarOperation::Get => unsafe { access_named_ivar(env, receiver, name, None) },
        IvarOperation::Set => unsafe { access_named_ivar(env, receiver, name, Some(value)) }
            .map(|_| Value::NIL),
        IvarOperation::Defined => {
            let object = nat_rust_ivar_receiver(receiver);
            if object.is_null() {
                Ok(Value::from_bool(false))
            } else {
                unsafe { access_ivar(env, object, name, Value::NIL, operation) }
            }
        }
        IvarOperation::Remove | IvarOperation::List => crate::abort(),
    };
    outcome
}

/// # Safety
///
/// The environment and values must remain live across callbacks. Both outcome
/// slots must be writable, and the operation must match the native enum.
pub(crate) unsafe fn nat_rust_reflect_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    value: Value,
    operation: IvarOperation) -> RubyResult<Value> {
    let outcome = (|| {
        let coerce_name = || {
            nat_rust_coerce_ivar_name(env, name).map(|name| name as *mut c_void)
        };
        let (object, symbol) = match operation {
            IvarOperation::Defined => {
                let object = nat_rust_ivar_receiver(receiver);
                if object.is_null() {
                    return Ok(Value::from_bool(false));
                }
                (object, coerce_name()?)
            }
            IvarOperation::Get => {
                let symbol = coerce_name()?;
                return unsafe { access_named_ivar(env, receiver, symbol, None) };
            }
            IvarOperation::Set => {
                let symbol = coerce_name()?;
                return unsafe { access_named_ivar(env, receiver, symbol, Some(value)) };
            }
            IvarOperation::Remove => {
                let symbol = coerce_name()?;
                (mutable_ivar_receiver(env, receiver)?, symbol)
            }
            IvarOperation::List => (nat_rust_ivar_receiver(receiver), null_mut()),
        };
        unsafe { access_ivar(env, object, symbol, value, operation) }
    })();
    outcome
}

#[derive(Clone, Copy)]
pub(crate) struct Entry<T> {
    pub(crate) name: *mut c_void,
    pub(crate) value: T,
    hash: usize,
}

const MAX_BUCKETS: usize = (isize::MAX as usize) / size_of::<*mut c_void>();

// The owner serializes access with the GC lock. Each bucket keeps its
// entries in insertion order; iteration goes bucket by bucket.
#[derive(Clone)]
pub(crate) struct SymbolTable<T: Copy> {
    buckets: Vec<Vec<Entry<T>>>,
    len: usize,
}

pub(crate) type InstanceVariables = SymbolTable<Value>;

pub(crate) fn allocate<T>(value: T) -> *mut T {
    let address = unsafe { malloc(size_of::<T>()) }.cast::<T>();
    if address.is_null() {
        crate::abort();
    }
    unsafe { address.write(value) };
    address
}

impl<T: Copy> SymbolTable<T> {
    pub(crate) fn new(capacity: usize) -> Self {
        let mut buckets = Vec::new();
        buckets.resize_with(capacity, Vec::new);
        Self { buckets, len: 0 }
    }

    fn index(&self, hash: usize) -> usize {
        hash & self.buckets.len().wrapping_sub(1)
    }

    fn at_least_load_percent(&self, percent: usize) -> bool {
        (self.len as u128).wrapping_mul(100) >= (self.buckets.len() as u128).wrapping_mul(percent as u128)
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = &Entry<T>> {
        self.buckets.iter().flatten()
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    fn rehash(&mut self) {
        let target = self.len.max(4).wrapping_mul(2).wrapping_add(1);
        if target > MAX_BUCKETS {
            crate::abort();
        }
        let mut capacity = 16usize;
        while capacity < target {
            capacity = capacity.wrapping_mul(2);
        }
        if capacity == self.buckets.len() {
            return;
        }
        let mut replacement = Self::new(capacity);
        for entry in self.entries() {
            // Append to each new chain in scan order, as in the original table.
            let index = replacement.index(entry.hash);
            replacement.buckets[index].push(*entry);
        }
        replacement.len = self.len;
        *self = replacement;
    }

    pub(crate) fn find(&self, name: *mut c_void) -> Option<&Entry<T>> {
        let index = self.index(identity_hash(name as u64));
        self.buckets[index].iter().find(|entry| entry.name == name)
    }


    /// The entry for `name`, adding one holding `value` when there is none;
    /// true when it was added.
    pub(crate) fn insert(&mut self, name: *mut c_void, value: T) -> (&mut Entry<T>, bool) {
        if self.at_least_load_percent(76) {
            self.rehash();
        }
        let hash = identity_hash(name as u64);
        let index = self.index(hash);
        if let Some(position) = self.buckets[index].iter().position(|entry| entry.name == name) {
            return (&mut self.buckets[index][position], false);
        }
        self.buckets[index].push(Entry { name, value, hash });
        self.len = self.len.wrapping_add(1);
        let last = self.buckets[index].len().wrapping_sub(1);
        (&mut self.buckets[index][last], true)
    }

    pub(crate) fn unlink(&mut self, name: *mut c_void) -> Option<Entry<T>> {
        let index = self.index(identity_hash(name as u64));
        let position = self.buckets[index].iter().position(|entry| entry.name == name)?;
        let entry = self.buckets[index].remove(position);
        self.len = self.len.wrapping_sub(1);
        if !self.at_least_load_percent(25) {
            self.rehash();
        }
        Some(entry)
    }

    pub(crate) fn clear(&mut self) {
        for bucket in &mut self.buckets {
            bucket.clear();
        }
        self.len = 0;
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
    allocate(source.clone())
}

unsafe fn get_ivar(table: *const InstanceVariables, name: *mut c_void) -> Option<Value> {
    let table = unsafe { table.as_ref() }?;
    let entry = table.find(name);
    entry.as_ref().map(|entry| entry.value)
}

unsafe fn set_ivar(owner: *mut *mut InstanceVariables, name: *mut c_void, value: Value) {
    if unsafe { owner.read() }.is_null() {
        unsafe { owner.write(allocate(InstanceVariables::new(32))) };
    }
    let table = unsafe { &mut *owner.read() };
    let (entry, inserted) = table.insert(name, value);
    if !inserted {
        { (*entry).value = value };
    }
}

unsafe fn remove_ivar(table: *mut InstanceVariables, name: *mut c_void) -> Option<Value> {
    let table = unsafe { table.as_mut() }?;
    table.unlink(name).map(|entry| entry.value)
}

unsafe fn list_ivar_names(table: *const InstanceVariables) -> RubyResult<Value> {
    let table = unsafe { table.as_ref() };
    let (_, result) = Gc::<ArrayObject>::create(table.map_or(0, |table| table.len))?;
    if let Some(table) = table {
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
}

/// # Safety
///
/// The caller holds the GC lock and keeps the table owner and operands live.
/// The table slot may be null when listing on a receiver without ivars. The
/// caller validates names and mutability.
pub(crate) unsafe fn nat_rust_access_ivar_table(
    env: crate::env::EnvRef, owner: *mut *mut InstanceVariables, name: *mut c_void, value: Value,
    operation: IvarOperation) -> RubyResult<Value> {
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
                raise_missing_ivar(env, name)
            }
        }
        IvarOperation::List => unsafe { list_ivar_names(table) },
    };
    outcome
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_ivars(
    table: *const InstanceVariables,
    visitor: *mut c_void,
    payload: *mut u64,
) -> Status {
    let Some(table) = (unsafe { table.as_ref() }) else { return Status::Ok };
    for entry in table.entries() {
        let (name, value) = ((*entry).name, (*entry).value);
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

fn raise_missing_ivar(env: crate::env::EnvRef, name: *mut c_void) -> RubyResult<Value> {
    use crate::errors::Part;
    let outcome = {
        let name = Value::from_bits(name as u64);
        crate::errors::raise_name_error(env, name, &[Part::Text(b"instance variable "), Part::Display(name), Part::Text(b" not defined")])
    };
    outcome
}

// The object holding the receiver's instance variables, or null for values
// that can't have any.
fn nat_rust_ivar_receiver(receiver: Value) -> *mut c_void {
    if crate::object::value_has_instance_variables(receiver) { receiver.to_bits() as *mut c_void } else { core::ptr::null_mut() }
}

// An instance variable name: a Symbol or String that names one.
fn nat_rust_coerce_ivar_name(env: crate::env::EnvRef, name: Value) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = crate::module_object::symbol_argument(env, name)?;
        if !crate::symbol_object::is_instance_variable_name(symbol) {
            let reported = if crate::object::is_string(name) { name } else { symbol };
            return crate::errors::raise_name_error(
                env, reported, &[Part::Text(b"`"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")],
            );
        }
        Ok(symbol.to_bits())
    })();
    outcome
}

fn nat_rust_check_ivar_mutable(env: crate::env::EnvRef, receiver: Value) -> RubyResult<u64> {
    let outcome = crate::assert_not_frozen(env, receiver).map(|_| receiver.to_bits());
    outcome
}

/// Reads, writes, removes, or lists instance variables of `receiver` (null
/// for values that can't have any), validating the name first.
///
/// # Safety
///
/// `receiver` (if not null) must be a live heap object and the outcome
/// slots writable.
pub(crate) unsafe fn nat_rust_access_ivar(
    env: crate::env::EnvRef, mut receiver: *mut c_void, name: *mut c_void, value: Value, operation: IvarOperation, payload: *mut u64,
) -> Status {
    use crate::errors::Part;
    let _lock = crate::gc::GcLock::new();
    let outcome = (|| {
        let receiver_value = Value::from_bits(receiver as u64);
        if matches!(operation, IvarOperation::Set) {
            crate::assert_not_frozen(env, receiver_value)?;
        }
        let symbol = Value::from_bits(name as u64);
        if !matches!(operation, IvarOperation::List) && !crate::symbol_object::is_instance_variable_name(symbol) {
            let parts = [Part::Text(b"'"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")];
            if matches!(operation, IvarOperation::Remove) {
                return crate::errors::raise(env, c"NameError", &parts);
            }
            return crate::errors::raise_name_error(env, symbol, &parts);
        }
        if matches!(operation, IvarOperation::List) && !receiver.is_null() && crate::object::type_of(receiver_value) == crate::object::FLOAT {
            receiver = core::ptr::null_mut();
        }
        Ok(())
    })();
    if let Err(exit) = outcome {
        return unsafe { crate::write_outcome(Err(exit), payload) };
    }
    let table = if receiver.is_null() { core::ptr::null_mut() } else { unsafe { crate::object::ivars_slot(receiver) } };
    unsafe { crate::write_value_outcome(nat_rust_access_ivar_table(env, table, name, value, operation), payload) }
}
