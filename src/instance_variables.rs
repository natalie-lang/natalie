use crate::object::Gc;
use crate::{
    nat_rust_append_symbol, nat_rust_visit_cell, nat_rust_visit_value, read_outcome, value::identity_hash, ArrayObject, RubyResult, Value,
};
use alloc::{boxed::Box, vec::Vec};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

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
        if crate::symbol_object::is_instance_variable_name(Value::from_bits(name as u64)) && try_write(object, name, value) {
            return Ok(value);
        }
        return access_ivar(env, Some(object), name, value, IvarOperation::Set);
    }
    let Some(object) = nat_rust_ivar_receiver(receiver) else {
        return Ok(Value::NIL);
    };
    if crate::symbol_object::is_instance_variable_name(Value::from_bits(name as u64)) {
        return Ok(read_ivars(object, |slot| slot.get(name)).unwrap_or(Value::NIL));
    }
    access_ivar(env, Some(object), name, Value::NIL, IvarOperation::Get)
}

#[no_mangle]
pub(crate) extern "C" fn rb_ivar_defined(receiver: Value, name: Value) -> Value {
    let object = nat_rust_ivar_receiver(receiver);
    Value::from_bool(object.is_some_and(|object| snapshot(object, |slot| slot.get(name.to_bits() as *mut c_void).is_some())))
}

/// Native extensions can use symbols that cannot name a Ruby instance variable.
pub(crate) fn access_native_ivar(env: crate::env::EnvRef, receiver: Value, name: *mut c_void, write: Option<Value>) -> RubyResult<Value> {
    let lock = crate::gc::GcLock::new();
    let object = nat_rust_ivar_receiver(receiver);
    if let Some(value) = write {
        mutable_ivar_receiver(env, receiver)?;
        return nat_rust_access_ivar_table(&lock, env, object, name, value, IvarOperation::Set);
    }
    nat_rust_access_ivar_table(&lock, env, object, name, Value::NIL, IvarOperation::Get)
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

#[repr(align(16))]
struct IvarShape {
    names: [usize; PACKED_IVAR_LIMIT],
    len: usize,
    child: AtomicPtr<IvarShape>,
    sibling: Option<&'static IvarShape>,
}

static EMPTY_IVAR_SHAPE: IvarShape = IvarShape { names: [0; PACKED_IVAR_LIMIT], len: 0, child: AtomicPtr::new(null_mut()), sibling: None };

impl IvarShape {
    fn names(&self) -> &[usize] {
        &self.names[..self.len]
    }

    fn slot(&self, name: *mut c_void) -> Option<usize> {
        self.names().iter().position(|&key| key == name as usize)
    }

    // Publish a new edge like MRI's get_next_shape_internal_atomic.
    // Readers can follow the immutable sibling chain without locking.
    fn add(&'static self, name: usize) -> Option<&'static Self> {
        loop {
            let head = self.child.load(Ordering::Acquire);
            // SAFETY: published shapes are never reclaimed.
            let sibling = unsafe { head.as_ref() };
            let mut next = sibling;
            while let Some(child) = next {
                if child.names[self.len] == name {
                    return Some(child);
                }
                next = child.sibling;
            }

            let mut names = self.names;
            *names.get_mut(self.len)? = name;
            let count = IVAR_SHAPE_COUNT.load(Ordering::Relaxed);
            if count == IVAR_SHAPE_LIMIT {
                return None;
            }
            if IVAR_SHAPE_COUNT.compare_exchange_weak(count, count + 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
                continue;
            }
            let shape = Box::into_raw(Box::new(Self { names, len: self.len + 1, child: AtomicPtr::new(null_mut()), sibling }));
            if self.child.compare_exchange(head, shape, Ordering::Release, Ordering::Relaxed).is_ok() {
                // SAFETY: the child list owns this shape for the process lifetime.
                return Some(unsafe { &*shape });
            }
            // SAFETY: the failed publication left us as sole owner. Look
            // for a competing insertion of the same name before retrying.
            unsafe { drop(Box::from_raw(shape)) };
            IVAR_SHAPE_COUNT.fetch_sub(1, Ordering::Relaxed);
        }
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

// Like MRI, publish the shape and slot together. Shapes are immortal and
// aligned, so the slot fits in the low bits. Never dereference cached bits.
#[repr(transparent)]
pub(crate) struct IvarReadCache(AtomicUsize);
const SLOT_MASK: usize = PACKED_IVAR_LIMIT - 1;
const _: () = assert!(PACKED_IVAR_LIMIT.is_power_of_two() && core::mem::align_of::<IvarShape>() > SLOT_MASK);

/// Reads a compiled ivar, looking up its slot on a shape cache miss.
///
/// # Safety
///
/// `cache` points to a zero-initialized cache belonging to this read site.
pub(crate) unsafe fn read_cached_ivar(
    env: crate::env::EnvRef,
    receiver: Value,
    cache: *mut IvarReadCache,
    symbol: Value,
) -> RubyResult<Value> {
    let Some(owner) = nat_rust_ivar_receiver(receiver) else { return Ok(Value::NIL) };
    let cache = unsafe { &*cache };
    let cached = cache.0.load(Ordering::Relaxed);
    if cached != 0 {
        let hit = read_ivars(owner, |slot| {
            let (shape, values) = slot.shaped()?;
            if core::ptr::from_ref(shape).addr() == cached & !SLOT_MASK {
                values.get(cached & SLOT_MASK).copied()
            } else {
                None
            }
        });
        if let Some(value) = hit {
            return Ok(value);
        }
    }

    let name = symbol.to_bits() as *mut c_void;
    if !crate::symbol_object::is_instance_variable_name(symbol) {
        return access_named_ivar(env, receiver, name, None);
    }
    Ok(read_ivars(owner, |slot| {
        if let Some((shape, values)) = slot.shaped() {
            if let Some(index) = shape.slot(name) {
                cache.0.store(core::ptr::from_ref(shape).addr() | index, Ordering::Relaxed);
                return values[index];
            }
            return Value::NIL;
        }
        slot.get(name).unwrap_or(Value::NIL)
    }))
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

pub(crate) const EMBEDDED_IVARS: usize = 2;
const INLINE_SHAPE_TAG: usize = 1;
const _: () = assert!(core::mem::align_of::<IvarShape>() > INLINE_SHAPE_TAG);

fn embedded_shape(table: *const InstanceVariables) -> Option<&'static IvarShape> {
    if table.addr() & INLINE_SHAPE_TAG == 0 {
        return None;
    }
    let shape = table.map_addr(|address| address & !INLINE_SHAPE_TAG).cast::<IvarShape>();
    Some(unsafe { &*shape })
}

fn tagged_shape(shape: &'static IvarShape) -> *mut InstanceVariables {
    core::ptr::from_ref(shape).cast_mut().cast::<InstanceVariables>().map_addr(|address| address | INLINE_SHAPE_TAG)
}

/// # Safety
///
/// An embedded shape requires initialized value slots in `source` and room
/// for those slots in `destination`. The GC lock protects both objects.
pub(crate) unsafe fn copy_ivar_storage(
    table: *const InstanceVariables,
    source: *const Value,
    destination: *mut Value,
) -> *mut InstanceVariables {
    if let Some(shape) = embedded_shape(table) {
        unsafe { core::ptr::copy(source, destination, shape.len) };
        return table.cast_mut();
    }
    unsafe { nat_rust_ivar_table_copy(table) }
}

/// # Safety
///
/// Embedded values must be initialized and the visitor must be valid.
pub(crate) unsafe fn trace_ivar_storage(table: *const InstanceVariables, values: *const Value, visitor: *mut c_void) {
    if let Some(shape) = embedded_shape(table) {
        for index in 0..shape.len {
            unsafe { nat_rust_visit_value(visitor, values.add(index).read()) };
        }
    } else {
        unsafe { nat_rust_trace_ivars(table, visitor) };
    }
}

/// A null table denotes an object without instance variables.
/// The native owner holds the GC lock for access and gives drop exclusive access.
///
/// # Safety
///
/// `table` is null, a tagged inline shape, or a table allocated by this
/// module. A table must have no remaining users.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ivar_table_drop(table: *mut InstanceVariables) {
    if !table.is_null() && embedded_shape(table).is_none() {
        unsafe {
            drop(Box::from_raw(table));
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
    Box::into_raw(Box::new(source.clone()))
}

fn list_ivar_names(slot: Option<&IvarSlot<'_>>) -> RubyResult<Value> {
    let (_, result) = Gc::<ArrayObject>::create(slot.map_or(0, IvarSlot::len))?;
    let append = |name: *mut c_void| {
        if !crate::symbol_object::is_instance_variable_name(Value::from_bits(name as u64)) {
            return Ok(());
        }
        let mut detail = 0;
        let status = nat_rust_append_symbol(result.to_bits() as *mut c_void, name, &mut detail);
        read_outcome(status, detail).map(|_| ())
    };
    if let Some(slot) = slot {
        if let Some((shape, values)) = slot.shaped() {
            for (name, _) in shape.entries(values) {
                append(name)?;
            }
        } else if let Some(table) = slot.table() {
            for (name, _) in table.entries() {
                append(name)?;
            }
        }
    }
    Ok(result)
}

// The same guard protects both the table word and the optional slots in the
// tail of an ordinary Object cell.
struct IvarSlot<'a> {
    table: &'a mut *mut InstanceVariables,
    inline_values: *mut Value,
}

impl IvarSlot<'_> {
    // Only plain objects have inline slots. The allocator reserves and zeroes
    // both slots. Borrow them only for the duration of the read or write.
    fn inline(&self, len: usize) -> &[Value] {
        let slots = unsafe { self.inline_values.cast::<[Value; EMBEDDED_IVARS]>().as_ref() }.unwrap_or_else(|| crate::abort());
        slots.get(..len).unwrap_or_else(|| crate::abort())
    }

    fn set_inline(&mut self, index: usize, value: Value) {
        let slots = unsafe { self.inline_values.cast::<[Value; EMBEDDED_IVARS]>().as_mut() }.unwrap_or_else(|| crate::abort());
        *slots.get_mut(index).unwrap_or_else(|| crate::abort()) = value;
    }

    fn table(&self) -> Option<&InstanceVariables> {
        if embedded_shape(*self.table).is_some() {
            return None;
        }
        unsafe { self.table.as_ref() }
    }

    fn shaped(&self) -> Option<(&'static IvarShape, &[Value])> {
        if let Some(shape) = embedded_shape(*self.table) {
            return Some((shape, self.inline(shape.len)));
        }
        match &self.table()?.0 {
            IvarStorage::Shaped { shape, values } => Some((*shape, values)),
            _ => None,
        }
    }

    fn len(&self) -> usize {
        embedded_shape(*self.table).map_or_else(|| self.table().map_or(0, InstanceVariables::len), |shape| shape.len)
    }

    fn get(&self, name: *mut c_void) -> Option<Value> {
        if let Some(shape) = embedded_shape(*self.table) {
            return self.inline(shape.len).get(shape.slot(name)?).copied();
        }
        self.table()?.get(name)
    }

    fn set(&mut self, name: *mut c_void, value: Value) {
        let shape = embedded_shape(*self.table);
        if let Some(shape) = shape {
            if let Some(index) = shape.slot(name) {
                self.set_inline(index, value);
                return;
            }
        }
        if shape.is_some() || (self.table.is_null() && !self.inline_values.is_null()) {
            let shape = shape.unwrap_or(&EMPTY_IVAR_SHAPE);
            if shape.len < EMBEDDED_IVARS {
                if let Some(next) = shape.add(name as usize) {
                    self.set_inline(shape.len, value);
                    *self.table = tagged_shape(next);
                    return;
                }
            }
            let values = self.inline(shape.len).to_vec();
            *self.table = Box::into_raw(Box::new(InstanceVariables(IvarStorage::Shaped { shape, values })));
        } else if self.table.is_null() {
            *self.table = Box::into_raw(Box::new(InstanceVariables::new()));
        }
        if let Some(table) = unsafe { self.table.as_mut() } {
            table.set(name, value);
        }
    }

    fn remove(&mut self, name: *mut c_void) -> Option<Value> {
        if let Some(shape) = embedded_shape(*self.table) {
            let index = shape.slot(name)?;
            let removed = *self.inline(shape.len).get(index)?;
            if shape.len == 1 {
                *self.table = null_mut();
            } else if let Some(next) = shape.without(index) {
                let remaining = *self.inline(shape.len).get(1usize.wrapping_sub(index))?;
                self.set_inline(0, remaining);
                *self.table = tagged_shape(next);
            } else {
                let values = self.inline(shape.len);
                let mut entries: Vec<_> = shape.entries(values).collect();
                entries.remove(index);
                *self.table = Box::into_raw(Box::new(InstanceVariables(IvarStorage::Packed(entries))));
            }
            return Some(removed);
        }
        let table = unsafe { self.table.as_mut() }?;
        let removed = table.remove(name)?;
        if table.len() == 0 {
            let empty = core::mem::replace(self.table, null_mut());
            unsafe { nat_rust_ivar_table_drop(empty) };
        }
        Some(removed)
    }
}

// Collector-locked operations, such as copies, exclude independent
// access to the same stripe. Fork already waits for all local guards.
static IVAR_STRIPES: [crate::gc::StorageLock; 4096] = [const { crate::gc::StorageLock::new() }; 4096];

fn stripe(receiver: Value) -> &'static crate::gc::StorageLock {
    &IVAR_STRIPES[identity_hash(receiver.to_bits()) % IVAR_STRIPES.len()]
}

pub(crate) fn lock_ivars(receiver: Value) -> crate::gc::SharedStorage<'static> {
    stripe(receiver).scoped(receiver)
}

fn try_write(receiver: Value, name: *mut c_void, value: Value) -> bool {
    let Some(_guard) = stripe(receiver).try_local() else { return false };
    // Shape publication and native table growth never acquire the GC
    // lock or run Ruby, even on the first write to a new slot.
    edit_ivars(receiver, |slot| slot.set(name, value));
    core::hint::black_box(receiver);
    true
}

// The caller holds either lock. Borrow a copy of the table word so that
// simultaneous readers never form aliasing mutable references.
fn snapshot<R>(receiver: Value, read: impl FnOnce(&IvarSlot<'_>) -> R) -> R {
    let (table, inline_values) = crate::object::ivars_slot(receiver);
    let mut local = unsafe { table.read() };
    let result = read(&IvarSlot { table: &mut local, inline_values });
    core::hint::black_box(receiver);
    result
}

// No callbacks, allocations, or nested locks inside read.
fn read_ivars<R>(receiver: Value, read: impl FnOnce(&IvarSlot<'_>) -> R) -> R {
    if let Some(_guard) = stripe(receiver).try_local() {
        return snapshot(receiver, read);
    }
    let _lock = lock_ivars(receiver);
    snapshot(receiver, read)
}

fn edit_ivars<R>(receiver: Value, edit: impl FnOnce(&mut IvarSlot<'_>) -> R) -> R {
    let (table, inline_values) = crate::object::ivars_slot(receiver);
    edit(&mut IvarSlot { table: unsafe { &mut *table }, inline_values })
}

/// Runs an instance variable operation on `receiver`'s table. The caller
/// validates names and mutability.
pub(crate) fn nat_rust_access_ivar_table(
    _lock: &crate::gc::GcLock,
    env: crate::env::EnvRef,
    receiver: Option<Value>,
    name: *mut c_void,
    value: Value,
    operation: IvarOperation,
) -> RubyResult<Value> {
    let _guard = receiver.map(lock_ivars);
    match operation {
        IvarOperation::Defined => Ok(Value::from_bool(receiver.is_some_and(|object| snapshot(object, |slot| slot.get(name).is_some())))),
        IvarOperation::Get => Ok(receiver.and_then(|object| snapshot(object, |slot| slot.get(name))).unwrap_or(Value::NIL)),
        IvarOperation::Set => {
            if let Some(object) = receiver {
                edit_ivars(object, |slot| slot.set(name, value));
            }
            Ok(value)
        }
        IvarOperation::Remove => match receiver.and_then(|object| edit_ivars(object, |slot| slot.remove(name))) {
            Some(removed) => Ok(removed),
            None => raise_missing_ivar(env, name),
        },
        IvarOperation::List => match receiver {
            Some(object) => snapshot(object, |slot| list_ivar_names(Some(slot))),
            None => list_ivar_names(None),
        },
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
