use crate::object::Gc;
use crate::{
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome, value::identity_hash, ArrayObject, RubyResult, Value,
};
use alloc::{boxed::Box, vec::Vec};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicUsize, Ordering};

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

fn mutable_ivar_receiver(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    nat_rust_check_ivar_mutable(env, receiver).map(Value::from_bits)
}

fn access_ivar(
    env: crate::env::EnvRef,
    object: Option<Value>,
    name: *mut c_void,
    value: Value,
    operation: IvarOperation,
) -> RubyResult<Value> {
    nat_rust_access_ivar(env, object, name, value, operation).map(Value::from_bits)
}

/// Read or write an ivar using a symbol already resolved by the caller.
pub(crate) fn access_named_ivar(env: crate::env::EnvRef, receiver: Value, name: *mut c_void, write: Option<Value>) -> RubyResult<Value> {
    if let Some(value) = write {
        let object = mutable_ivar_receiver(env, receiver)?;
        return access_ivar(env, Some(object), name, value, IvarOperation::Set);
    }
    let Some(object) = nat_rust_ivar_receiver(receiver) else {
        return Ok(Value::NIL);
    };
    access_ivar(env, Some(object), name, Value::NIL, IvarOperation::Get)
}

/// A compiled ivar get, set, or defined? check.
pub(crate) fn nat_rust_access_compiled_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    name: *mut c_void,
    value: Value,
    operation: IvarOperation,
) -> RubyResult<Value> {
    let outcome = match operation {
        IvarOperation::Get => access_named_ivar(env, receiver, name, None),
        IvarOperation::Set => access_named_ivar(env, receiver, name, Some(value)).map(|_| Value::NIL),
        IvarOperation::Defined => match nat_rust_ivar_receiver(receiver) {
            None => Ok(Value::from_bool(false)),
            Some(object) => access_ivar(env, Some(object), name, Value::NIL, operation),
        },
        IvarOperation::Remove | IvarOperation::List => crate::abort(),
    };
    outcome
}

pub(crate) fn nat_rust_reflect_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    value: Value,
    operation: IvarOperation,
) -> RubyResult<Value> {
    let outcome = (|| {
        let coerce_name = || nat_rust_coerce_ivar_name(env, name).map(|name| name as *mut c_void);
        let (object, symbol) = match operation {
            IvarOperation::Defined => {
                let Some(object) = nat_rust_ivar_receiver(receiver) else {
                    return Ok(Value::from_bool(false));
                };
                (Some(object), coerce_name()?)
            }
            IvarOperation::Get => {
                let symbol = coerce_name()?;
                return access_named_ivar(env, receiver, symbol, None);
            }
            IvarOperation::Set => {
                let symbol = coerce_name()?;
                return access_named_ivar(env, receiver, symbol, Some(value));
            }
            IvarOperation::Remove => {
                let symbol = coerce_name()?;
                (Some(mutable_ivar_receiver(env, receiver)?), symbol)
            }
            IvarOperation::List => (nat_rust_ivar_receiver(receiver), null_mut()),
        };
        access_ivar(env, object, symbol, value, operation)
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

const PACKED_IVAR_LIMIT: usize = 16;
// Shapes live for the whole process, like their interned Symbol names.
const IVAR_SHAPE_LIMIT: usize = 4096;
static IVAR_SHAPE_COUNT: AtomicUsize = AtomicUsize::new(0);

struct IvarShape {
    names: [usize; PACKED_IVAR_LIMIT],
    len: usize,
    transitions: crate::gc::GcCell<Vec<(usize, &'static IvarShape)>>,
}

static EMPTY_IVAR_SHAPE: IvarShape = IvarShape { names: [0; PACKED_IVAR_LIMIT], len: 0, transitions: crate::gc::GcCell::new(Vec::new()) };

impl IvarShape {
    fn names(&self) -> &[usize] {
        &self.names[..self.len]
    }

    fn slot(&self, name: *mut c_void) -> Option<usize> {
        self.names().iter().position(|&key| key == name as usize)
    }

    fn add(&'static self, name: usize) -> Option<&'static Self> {
        self.transitions.with(|transitions| {
            if let Some(&(_, shape)) = transitions.iter().find(|&&(key, _)| key == name) {
                return Some(shape);
            }

            let count = IVAR_SHAPE_COUNT.load(Ordering::Relaxed);
            if count == IVAR_SHAPE_LIMIT {
                return None;
            }

            let mut names = self.names;
            *names.get_mut(self.len)? = name;
            let shape = Box::leak(Box::new(Self { names, len: self.len.wrapping_add(1), transitions: crate::gc::GcCell::new(Vec::new()) }));
            transitions.push((name, shape));
            IVAR_SHAPE_COUNT.store(count.wrapping_add(1), Ordering::Relaxed);
            Some(shape)
        })
    }

    fn without(&'static self, removed: usize) -> Option<&'static Self> {
        let mut shape = &EMPTY_IVAR_SHAPE;
        for (slot, &name) in self.names().iter().enumerate() {
            if slot != removed {
                shape = shape.add(name)?;
            }
        }
        Some(shape)
    }

    fn entries<'a>(&'a self, values: &'a [Value]) -> impl Iterator<Item = (*mut c_void, Value)> + 'a {
        self.names().iter().zip(values).map(|(&name, &value)| (name as *mut c_void, value))
    }
}

// One writable slot emitted for each compiled ivar read. The GC lock
// protects the shape and index as a pair.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct IvarReadCache {
    shape: *const IvarShape,
    slot: usize,
}

/// Reads a compiled ivar, resolving its name on a cache miss.
///
/// # Safety
///
/// `cache` points to a zero-initialized cache belonging to this read site.
pub(crate) unsafe fn read_cached_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    cache: *mut IvarReadCache,
    intern: impl FnOnce() -> RubyResult<Value>,
) -> RubyResult<Value> {
    let lock = crate::gc::GcLock::new();
    let owner = nat_rust_ivar_receiver(receiver);
    let cached = unsafe { cache.read() };
    let hit = with_ivars(&lock, owner, |slot| {
        let table = slot.as_ref()?.table()?;
        match &table.0 {
            IvarStorage::Shaped { shape, values } if core::ptr::eq(*shape, cached.shape) => values.get(cached.slot).copied(),
            _ => None,
        }
    });
    if let Some(value) = hit {
        return Ok(value);
    }
    let name = intern()?.to_bits() as *mut c_void;
    let value = nat_rust_access_compiled_ivar(env, receiver, name, Value::NIL, IvarOperation::Get)?;
    with_ivars(&lock, owner, |slot| {
        if let Some(InstanceVariables(IvarStorage::Shaped { shape, .. })) = slot.as_ref().and_then(IvarSlot::table) {
            if let Some(index) = shape.slot(name) {
                unsafe { cache.write(IvarReadCache { shape: *shape, slot: index }) };
            }
        }
    });
    Ok(value)
}

#[derive(Clone)]
enum IvarStorage {
    Shaped { shape: &'static IvarShape, values: Vec<Value> },
    Packed(Vec<(*mut c_void, Value)>),
    Bucketed(SymbolTable<Value>),
}

#[derive(Clone)]
pub(crate) struct InstanceVariables(IvarStorage);

impl InstanceVariables {
    fn new() -> Self {
        Self(IvarStorage::Shaped { shape: &EMPTY_IVAR_SHAPE, values: Vec::new() })
    }

    fn len(&self) -> usize {
        match &self.0 {
            IvarStorage::Shaped { values, .. } => values.len(),
            IvarStorage::Packed(entries) => entries.len(),
            IvarStorage::Bucketed(table) => table.len,
        }
    }

    fn get(&self, name: *mut c_void) -> Option<Value> {
        match &self.0 {
            IvarStorage::Shaped { shape, values } => shape.slot(name).and_then(|slot| values.get(slot).copied()),
            IvarStorage::Packed(entries) => entries.iter().find(|&&(key, _)| key == name).map(|&(_, value)| value),
            IvarStorage::Bucketed(table) => table.find(name).map(|entry| entry.value),
        }
    }

    fn set(&mut self, name: *mut c_void, value: Value) {
        match &mut self.0 {
            IvarStorage::Shaped { shape, values } => {
                if let Some(slot) = shape.slot(name) {
                    values[slot] = value;
                } else if values.len() == PACKED_IVAR_LIMIT {
                    self.promote_to_buckets(name, value);
                } else if let Some(next) = shape.add(name as usize) {
                    values.push(value);
                    *shape = next;
                } else {
                    let mut entries: Vec<_> = shape.entries(values).collect();
                    entries.push((name, value));
                    self.0 = IvarStorage::Packed(entries);
                }
            }
            IvarStorage::Packed(entries) => {
                if let Some((_, stored)) = entries.iter_mut().find(|(key, _)| *key == name) {
                    *stored = value;
                } else if entries.len() < PACKED_IVAR_LIMIT {
                    entries.push((name, value));
                } else {
                    self.promote_to_buckets(name, value);
                }
            }
            IvarStorage::Bucketed(table) => table.insert(name, value).0.value = value,
        }
    }

    fn promote_to_buckets(&mut self, name: *mut c_void, value: Value) {
        let mut table = SymbolTable::new(PACKED_IVAR_LIMIT * 2);
        for (key, stored) in self.entries() {
            table.insert(key, stored);
        }
        table.insert(name, value);
        self.0 = IvarStorage::Bucketed(table);
    }

    fn remove(&mut self, name: *mut c_void) -> Option<Value> {
        match &mut self.0 {
            IvarStorage::Shaped { shape, values } => {
                let index = shape.slot(name)?;
                if let Some(next) = shape.without(index) {
                    let removed = values.remove(index);
                    *shape = next;
                    Some(removed)
                } else {
                    let mut entries: Vec<_> = shape.entries(values).collect();
                    let removed = entries.remove(index).1;
                    self.0 = IvarStorage::Packed(entries);
                    Some(removed)
                }
            }
            IvarStorage::Packed(entries) => {
                let index = entries.iter().position(|&(key, _)| key == name)?;
                Some(entries.remove(index).1)
            }
            IvarStorage::Bucketed(table) => table.unlink(name).map(|entry| entry.value),
        }
    }

    fn entries(&self) -> impl Iterator<Item = (*mut c_void, Value)> + '_ {
        let (shape, values, packed, bucketed) = match &self.0 {
            IvarStorage::Shaped { shape, values } => (*shape, values.as_slice(), &[][..], None),
            IvarStorage::Packed(entries) => (&EMPTY_IVAR_SHAPE, &[][..], entries.as_slice(), None),
            IvarStorage::Bucketed(table) => (&EMPTY_IVAR_SHAPE, &[][..], &[][..], Some(table)),
        };
        shape
            .entries(values)
            .chain(packed.iter().copied())
            .chain(bucketed.into_iter().flat_map(SymbolTable::entries).map(|entry| (entry.name, entry.value)))
    }
}

/// A null table denotes an object without instance variables.
/// The native owner holds the GC lock for access and gives drop exclusive access.
///
/// # Safety
///
/// `table` is null or a table this module allocated that nothing uses
/// afterward.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_drop(table: *mut InstanceVariables) {
    if !table.is_null() {
        unsafe {
            table.drop_in_place();
            free(table.cast());
        }
    }
}

/// # Safety
///
/// `source` is null or points to a live table, and the caller holds the GC
/// lock.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_copy(source: *const InstanceVariables) -> *mut InstanceVariables {
    let Some(source) = (unsafe { source.as_ref() }) else { return null_mut() };
    allocate(source.clone())
}

fn list_ivar_names(table: Option<&InstanceVariables>) -> RubyResult<Value> {
    let (_, result) = Gc::<ArrayObject>::create(table.map_or(0, InstanceVariables::len))?;
    if let Some(table) = table {
        for (name, _) in table.entries() {
            let mut detail = 0;
            let status = nat_rust_append_symbol(result.to_bits() as *mut c_void, name, &mut detail);
            read_outcome(status, detail)?;
        }
    }
    Ok(result)
}

// An object's instance variable table slot: null, or a table this module
// allocated. Only `with_ivars` makes one, under the GC lock.
struct IvarSlot<'a>(&'a mut *mut InstanceVariables);

impl IvarSlot<'_> {
    fn table(&self) -> Option<&InstanceVariables> {
        unsafe { self.0.as_ref() }
    }

    fn table_mut(&mut self) -> Option<&mut InstanceVariables> {
        unsafe { self.0.as_mut() }
    }

    fn get(&self, name: *mut c_void) -> Option<Value> {
        self.table()?.get(name)
    }

    fn set(&mut self, name: *mut c_void, value: Value) {
        if self.0.is_null() {
            *self.0 = allocate(InstanceVariables::new());
        }
        let Some(table) = self.table_mut() else { return };
        table.set(name, value);
    }

    fn remove(&mut self, name: *mut c_void) -> Option<Value> {
        let table = self.table_mut()?;
        let removed = table.remove(name)?;
        if table.len() == 0 {
            let empty = core::mem::replace(self.0, null_mut());
            unsafe { nat_rust_ivar_table_drop(empty) };
        }
        Some(removed)
    }
}

/// Runs `use_slot` with `receiver`'s instance variable table slot, or None
/// for a receiver that can't have instance variables.
fn with_ivars<R>(_lock: &crate::gc::GcLock, receiver: Option<Value>, use_slot: impl FnOnce(Option<IvarSlot<'_>>) -> R) -> R {
    match receiver {
        None => use_slot(None),
        Some(object) => use_slot(Some(IvarSlot(unsafe { &mut *crate::object::ivars_slot(object) }))),
    }
}

/// Runs an instance variable operation on `receiver`'s table. The caller
/// validates names and mutability.
pub(crate) fn nat_rust_access_ivar_table(
    lock: &crate::gc::GcLock,
    env: crate::env::EnvRef,
    receiver: Option<Value>,
    name: *mut c_void,
    value: Value,
    operation: IvarOperation,
) -> RubyResult<Value> {
    match operation {
        IvarOperation::Defined => {
            Ok(Value::from_bool(with_ivars(lock, receiver, |slot| slot.is_some_and(|slot| slot.get(name).is_some()))))
        }
        IvarOperation::Get => Ok(with_ivars(lock, receiver, |slot| slot.and_then(|slot| slot.get(name))).unwrap_or(Value::NIL)),
        IvarOperation::Set => {
            with_ivars(lock, receiver, |slot| slot.map(|mut slot| slot.set(name, value)));
            Ok(value)
        }
        IvarOperation::Remove => match with_ivars(lock, receiver, |slot| slot.and_then(|mut slot| slot.remove(name))) {
            Some(removed) => Ok(removed),
            None => raise_missing_ivar(env, name),
        },
        IvarOperation::List => with_ivars(lock, receiver, |slot| list_ivar_names(slot.as_ref().and_then(IvarSlot::table))),
    }
}

/// # Safety
///
/// `table` is null or points to a live table, and `visitor` comes from the
/// collector.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_ivars(table: *const InstanceVariables, visitor: *mut c_void) {
    let Some(table) = (unsafe { table.as_ref() }) else { return };
    if let IvarStorage::Shaped { values, .. } = &table.0 {
        // Shapes hold only immortal Symbols, so just mark the object's values.
        for &value in values {
            unsafe { nat_rust_visit_value(visitor, value) };
        }
        return;
    }
    for (name, value) in table.entries() {
        unsafe { nat_rust_visit_cell(visitor, name) };
        unsafe { nat_rust_visit_value(visitor, value) };
    }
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
fn nat_rust_ivar_receiver(receiver: Value) -> Option<Value> {
    crate::object::value_has_instance_variables(receiver).then_some(receiver)
}

// An instance variable name: a Symbol or String that names one.
fn nat_rust_coerce_ivar_name(env: crate::env::EnvRef, name: Value) -> RubyResult<u64> {
    use crate::errors::Part;
    let outcome = (|| {
        let symbol = crate::module_object::symbol_argument(env, name)?;
        if !crate::symbol_object::is_instance_variable_name(symbol) {
            let reported = if crate::object::is_string(name) { name } else { symbol };
            return crate::errors::raise_name_error(
                env,
                reported,
                &[Part::Text(b"`"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")],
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
pub(crate) fn nat_rust_access_ivar(
    env: crate::env::EnvRef,
    mut receiver: Option<Value>,
    name: *mut c_void,
    value: Value,
    operation: IvarOperation,
) -> crate::RubyResult<u64> {
    use crate::errors::Part;
    let _lock = crate::gc::GcLock::new();
    let outcome = (|| {
        let receiver_value = receiver.unwrap_or(Value::from_bits(0));
        if matches!(operation, IvarOperation::Set) {
            crate::assert_not_frozen(env, receiver_value)?;
        }
        let symbol = Value::from_bits(name as u64);
        if !matches!(operation, IvarOperation::List) && !crate::symbol_object::is_instance_variable_name(symbol) {
            let parts =
                [Part::Text(b"'"), crate::symbol_object::name_part(symbol), Part::Text(b"' is not allowed as an instance variable name")];
            if matches!(operation, IvarOperation::Remove) {
                return crate::errors::raise(env, c"NameError", &parts);
            }
            return crate::errors::raise_name_error(env, symbol, &parts);
        }
        if matches!(operation, IvarOperation::List) && receiver.is_some() && crate::object::type_of(receiver_value) == crate::object::FLOAT
        {
            receiver = None;
        }
        Ok(())
    })();
    if let Err(exit) = outcome {
        return Err(exit);
    }
    nat_rust_access_ivar_table(&_lock, env, receiver, name, value, operation).map(Value::to_bits)
}
