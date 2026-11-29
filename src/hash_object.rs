use crate::args::nat_rust_argument_value;
use crate::array_object::{array_pair, fetch_values, store_value, ArrayHandle};
use crate::object::Gc;
use crate::value::identity_hash;
use crate::send_with_arguments;
use crate::{
    append_hash, box_hash, elements_equal, hash_as_i64, nat_rust_string_append_parts, nat_rust_string_create, nat_rust_visit_cell, nat_rust_visit_value,
    read_outcome, read_value_outcome, value_hash, with_comparison, with_hashing, with_inspection, write_outcome,
    Block, Comparison, RecursionFrame, RubyResult, Status, Value,
    ORDERED_HASH_SEED,
};
use core::ffi::c_void;

// Part of HashData. Both values are traced,
// including the static value hidden while a default proc is installed.
#[derive(Clone, Copy)]
pub(crate) struct HashDefault {
    value: Value,
    proc: Value,
}

const _: () = assert!(core::mem::size_of::<HashDefault>() <= 16);
const _: () = assert!(core::mem::align_of::<HashDefault>() <= 8);

// A HashKey cell is a cell header followed by this data. The order links
// point to cell starts so a cursor can keep a removed successor reachable.
#[derive(Clone, Copy)]
pub(crate) struct HashKeyData {
    prev: *mut c_void,
    next: *mut c_void,
    bucket_next: *mut c_void,
    hash: usize,
    removed: bool,
    key: Value,
    value: Value,
}

const _: () = assert!(core::mem::size_of::<HashKeyData>() <= 56);
const _: () = assert!(core::mem::align_of::<HashKeyData>() <= 8);

fn entry_data(node: *mut c_void) -> *mut HashKeyData {
    node.cast::<u8>().wrapping_add(HASH_KEY_DATA_OFFSET).cast()
}

// These entry points require initialized storage except when initializing it.
pub(crate) unsafe fn nat_rust_hash_key_init(
    data: *mut HashKeyData,
    key: Value,
    value: Value,
    hash: usize,
) {
    unsafe {
        data.write(HashKeyData {
            prev: core::ptr::null_mut(),
            next: core::ptr::null_mut(),
            bucket_next: core::ptr::null_mut(),
            hash,
            removed: false,
            key,
            value,
        })
    };
}

/// # Safety
///
/// The initialized entry, visitor, and both outcome slots must be valid.
pub(crate) unsafe fn nat_rust_hash_trace_entry(
    data: *const HashKeyData,
    visitor: *mut c_void,
    payload: *mut u64,
) -> Status {
    let prev = unsafe { (*data).prev };
    let next = unsafe { (*data).next };
    let key = unsafe { (*data).key };
    let value = unsafe { (*data).value };
    let status = unsafe { nat_rust_visit_cell(visitor, prev, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { nat_rust_visit_cell(visitor, next, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { nat_rust_visit_value(visitor, key, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, value, payload) }
}

/// # Safety
///
/// The head slot must contain a valid circular list or null. The new node
/// must be unlinked. The offset locates the links in every live node.
unsafe fn link_key(
    head: *mut *mut c_void,
    node: *mut c_void,
) {
    let first = unsafe { head.read() };
    let links = entry_data(node);
    if first.is_null() {
        unsafe {
            (*links).prev = node;
            (*links).next = node;
            head.write(node);
        }
        return;
    }

    let first_links = entry_data(first);
    let last = unsafe { (*first_links).prev };
    unsafe {
        (*links).prev = last;
        (*links).next = first;
        (*entry_data(last)).next = node;
        (*first_links).prev = node;
    }
}

/// # Safety
///
/// The head must belong to a live circular list with the given offset.
unsafe fn clear_links(head: *mut c_void) {
    let mut node = head;
    loop {
        let links = entry_data(node);
        let next = unsafe { (*links).next };
        unsafe {
            (*links).removed = true;
            (*links).prev = core::ptr::null_mut();
            (*links).next = core::ptr::null_mut();
        }
        if next == head {
            break;
        }
        node = next;
    }
}

// Table access is serialized by the collector lock. The table owns only the
// bucket heads. Intrusive bucket links reuse entries
// across resizes and keep the order of comparisons within a bucket.
pub(crate) struct HashTable {
    buckets: *mut *mut c_void,
    capacity: usize,
    len: usize,
    revision: usize,
    compare_by_identity: bool,
}

const _: () = assert!(core::mem::size_of::<HashTable>() <= 40);
const _: () = assert!(core::mem::align_of::<HashTable>() <= 8);
const DEFAULT_BUCKETS: usize = 32;
const MAX_BUCKETS: usize = (isize::MAX as usize) / core::mem::size_of::<*mut c_void>();

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
}

fn bucket_capacity(entries: usize) -> Option<usize> {
    let target = entries.max(4).checked_mul(2)?.checked_add(1)?;
    if target > MAX_BUCKETS {
        return None;
    }
    let mut capacity = 16usize;
    while capacity < target {
        capacity = capacity.wrapping_mul(2);
    }
    (capacity <= MAX_BUCKETS).then_some(capacity)
}

impl HashTable {
    fn empty(capacity: usize, revision: usize, compare_by_identity: bool) -> Self {
        Self { buckets: core::ptr::null_mut(), capacity, len: 0, revision, compare_by_identity }
    }

    fn modified(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    unsafe fn resize(&mut self, capacity: usize) -> bool {
        if !self.buckets.is_null() && capacity == self.capacity {
            return true;
        }
        let buckets = unsafe { calloc(capacity, core::mem::size_of::<*mut c_void>()) }.cast::<*mut c_void>();
        if buckets.is_null() {
            return false;
        }

        let mut index = 0;
        if !self.buckets.is_null() {
            while index < self.capacity {
                let mut node = unsafe { self.buckets.add(index).read() };
                while !node.is_null() {
                    let links = entry_data(node);
                    let next = unsafe { (*links).bucket_next };
                    let slot = unsafe { buckets.add((*links).hash & capacity.wrapping_sub(1)) };
                    unsafe {
                        (*links).bucket_next = slot.read();
                        slot.write(node);
                    }
                    node = next;
                }
                index = index.wrapping_add(1);
            }
            // The prepend pass reverses each chain, including chains that
            // merged on shrink. Reverse once to restore the old scan order.
            index = 0;
            while index < capacity {
                let slot = unsafe { buckets.add(index) };
                let mut node = unsafe { slot.read() };
                let mut previous = core::ptr::null_mut();
                while !node.is_null() {
                    let links = entry_data(node);
                    let next = unsafe { (*links).bucket_next };
                    unsafe { (*links).bucket_next = previous };
                    previous = node;
                    node = next;
                }
                unsafe { slot.write(previous) };
                index = index.wrapping_add(1);
            }
        }
        unsafe { free(self.buckets.cast()) };
        self.buckets = buckets;
        self.capacity = capacity;
        true
    }

    unsafe fn bucket(&self, hash: usize) -> *mut *mut c_void {
        unsafe { self.buckets.add(hash & self.capacity.wrapping_sub(1)) }
    }
}

impl Drop for HashTable {
    fn drop(&mut self) {
        unsafe { free(self.buckets.cast()) };
    }
}

unsafe fn move_table(
    destination: *mut HashTable,
    source: *mut HashTable,
) {
    let mut moved = unsafe { source.read() };
    unsafe {
        source.write(HashTable::empty(
            DEFAULT_BUCKETS, moved.revision.wrapping_add(1), moved.compare_by_identity,
        ))
    };
    moved.revision = unsafe { (*destination).revision }.wrapping_add(1);
    unsafe {
        destination.drop_in_place();
        destination.write(moved);
    }
}

impl HashTable {
    // The entries must already be unlinked.
    fn clear(&mut self) {
        let empty = HashTable::empty(self.capacity, self.revision.wrapping_add(1), self.compare_by_identity);
        *self = empty;
    }

    /// Grows the buckets for `entries`. False when that's too many.
    ///
    /// # Safety
    ///
    /// Every bucketed node must be a live entry.
    unsafe fn reserve(&mut self, entries: usize) -> bool {
        let Some(capacity) = bucket_capacity(entries) else { return false };
        if self.buckets.is_null() {
            self.capacity = capacity;
        } else if capacity > self.capacity {
            if !unsafe { self.resize(capacity) } {
                return false;
            }
            self.modified();
        }
        true
    }
}

/// # Safety
///
/// The node must be live and absent from this table. All nodes use the same offset.
unsafe fn table_insert(
    table: *mut HashTable,
    node: *mut c_void,
) -> bool {
    let table = unsafe { &mut *table };
    if table.buckets.is_null() {
        if !unsafe { table.resize(table.capacity) } {
            return false;
        }
    } else if table.len > (table.capacity >> 2).wrapping_mul(3) {
        let Some(capacity) = bucket_capacity(table.len) else { return false };
        if !unsafe { table.resize(capacity) } {
            return false;
        }
    }
    let links = entry_data(node);
    let mut slot = unsafe { table.bucket((*links).hash) };
    while !unsafe { slot.read() }.is_null() {
        slot = unsafe { &raw mut (*entry_data(slot.read())).bucket_next };
    }
    unsafe {
        (*links).bucket_next = core::ptr::null_mut();
        slot.write(node);
    }
    table.len = table.len.wrapping_add(1);
    table.modified();
    true
}

/// # Safety
///
/// The node must be an entry in this table. All nodes use the same offset.
unsafe fn table_remove(
    table: *mut HashTable,
    node: *mut c_void,
) {
    let table = unsafe { &mut *table };
    let links = entry_data(node);
    let mut slot = unsafe { table.bucket((*links).hash) };
    while unsafe { slot.read() } != node {
        slot = unsafe { &raw mut (*entry_data(slot.read())).bucket_next };
    }
    unsafe {
        slot.write((*links).bucket_next);
        (*links).bucket_next = core::ptr::null_mut();
    }
    table.len = table.len.wrapping_sub(1);
    table.modified();
    if table.len < table.capacity >> 2 {
        if let Some(capacity) = bucket_capacity(table.len) {
            unsafe { table.resize(capacity) };
        }
    }
}

/// # Safety
///
/// The node must belong to the live circular list in the head slot. The
/// offset locates the links in every node.
unsafe fn unlink_key(
    head: *mut *mut c_void,
    node: *mut c_void,
) {
    let links = entry_data(node);
    let next = unsafe { (*links).next };
    unsafe { (*links).removed = true };
    if next == node {
        unsafe {
            (*links).prev = core::ptr::null_mut();
            (*links).next = core::ptr::null_mut();
            head.write(core::ptr::null_mut());
        }
        return;
    }

    let prev = unsafe { (*links).prev };
    let first = unsafe { head.read() };
    if first == node {
        unsafe { head.write(next) };
    } else if next == first {
        // A cursor at the old tail is finished when that entry is removed.
        unsafe { (*links).next = core::ptr::null_mut() };
    }
    // Removed entries keep their forward links to any remaining successors.
    unsafe {
        (*entry_data(prev)).next = next;
        (*entry_data(next)).prev = prev;
    }
}

/// # Safety
///
/// The head may be null. The cursor and its linked nodes must stay live.
/// The offset locates the links in every node.
unsafe fn next_key(head: *mut c_void, node: *mut c_void) -> *mut c_void {
    let mut links = entry_data(node);
    loop {
        let next = unsafe { (*links).next };
        if next.is_null() || (next == head && !unsafe { (*links).removed }) {
            return core::ptr::null_mut();
        }
        links = entry_data(next);
        if !unsafe { (*links).removed } {
            return next;
        }
    }
}

// Blocks insertion of new keys while it's alive.
struct HashIteration(Gc<HashObject>);

impl HashIteration {
    fn enter(hash: Gc<HashObject>) -> Self {
        let depth = hash.depth();
        unsafe { depth.write(depth.read().wrapping_add(1)) };
        Self(hash)
    }
}

impl Drop for HashIteration {
    fn drop(&mut self) {
        let depth = self.0.depth();
        unsafe { depth.write(depth.read().wrapping_sub(1)) };
    }
}

/// A copy of one entry, read during a walk.
#[derive(Clone, Copy)]
struct HashEntry {
    key: Value,
    value: Value,
    hash: usize,
}

extern "C" {
}

pub(crate) fn create_hash() -> RubyResult<Value> {
    Gc::<HashObject>::create(false).map(|hash| hash.value())
}

pub(crate) fn construct_flat(
    env: *mut c_void,
    destination: *mut c_void,
    count: usize,
    read: impl Fn(usize) -> Value,
) -> RubyResult<u64> {
    let destination = Value::from_bits(destination as u64);
    let mut index = 0;
    while index < count {
        let key = read(index);
        let value = read(index.wrapping_add(1));
        store_entry(env, destination, key, value)?;
        index = index.wrapping_add(2);
    }
    Ok(0)
}

fn construct_pairs(env: *mut c_void, destination: *mut c_void, rows: Value) -> RubyResult<u64> {
    let result = (|| {
        let destination = Value::from_bits(destination as u64);
        let Some(rows) = ArrayHandle::from_value(rows) else {
            return hash_invalid_pair_type(env, rows, 0);
        };
        let mut index = 0;
        while let Some(pair) = rows.get(index) {
            let Some(pair_array) = ArrayHandle::from_value(pair) else {
                return hash_invalid_pair_type(env, pair, index);
            };
            let count = pair_array.len();
            if count == 0 || count > 2 {
                return hash_invalid_pair_size(env, count);
            }
            let key = pair_array.get(0).unwrap_or(Value::NIL);
            let value = pair_array.get(1).unwrap_or(Value::NIL);
            store_entry(env, destination, key, value)?;
            index = index.wrapping_add(1);
        }
        Ok(0)
    })();
    result
}

fn iterate(hash: Gc<HashObject>, visit: impl FnMut(Value, Value) -> RubyResult<()>) -> RubyResult<u64> {
    let _iteration = HashIteration::enter(hash);
    visit_entries(hash, visit)
}

fn visit_entries(hash: Gc<HashObject>, mut visit: impl FnMut(Value, Value) -> RubyResult<()>) -> RubyResult<u64> {
    walk_entries(hash, |entry| {
        visit(entry.key, entry.value)?;
        Ok(false)
    })?;
    Ok(0)
}

// Keep the current cell start in a stack slot across the callback. A
// callback can unlink it, and the collector cannot trace interior pointers.
fn walk_entries(hash: Gc<HashObject>, mut matches: impl FnMut(HashEntry) -> RubyResult<bool>) -> RubyResult<bool> {
    let mut node = unsafe { hash.head().read() };
    while !node.is_null() {
        let current = live_entry(&node);
        let data = unsafe { entry_data(current).read() };
        if matches(HashEntry { key: data.key, value: data.value, hash: data.hash })? {
            return Ok(true);
        }
        let previous = live_entry(&node);
        let head = unsafe { hash.head().read() };
        node = unsafe { next_key(head, previous) };
    }
    Ok(false)
}

fn any_entry(hash: Gc<HashObject>, matches: impl FnMut(HashEntry) -> RubyResult<bool>) -> RubyResult<bool> {
    let _iteration = HashIteration::enter(hash);
    walk_entries(hash, matches)
}

fn hash_inspect(env: *mut c_void, handle: Gc<HashObject>, slot: *mut *const RecursionFrame) -> RubyResult<Value> {
    let result = unsafe {
        with_inspection(slot, handle.as_ptr().cast::<c_void>(), |recursive| {
            let mut payload = 0;
            let prefix = if recursive { c"{...}" } else { c"{" };
            let status = nat_rust_string_create(prefix.as_ptr(), false, &mut payload);
            let output = read_value_outcome(status, payload)?;
            if recursive {
                return Ok(output);
            }

            let mut first = true;
            let _iteration = HashIteration::enter(handle);
            walk_entries(handle, |entry| {
                let mut label = false;
                let key = render_inspection(env, entry.key, true, &mut label)?;
                let prefix = if first { core::ptr::null() } else { c", ".as_ptr() };
                let separator = if label { c": " } else { c" => " };
                let status = nat_rust_string_append_parts(
                    output, prefix, key, separator.as_ptr(), &mut payload,
                );
                read_outcome(status, payload)?;
                first = false;

                let value = render_inspection(env, entry.value, false, &mut label)?;
                let status = nat_rust_string_append_parts(
                    output, core::ptr::null(), value, core::ptr::null(), &mut payload,
                );
                read_outcome(status, payload)?;
                Ok(false)
            })?;
            let status = nat_rust_string_append_parts(
                output, c"}".as_ptr(), Value::NIL, core::ptr::null(), &mut payload,
            );
            read_outcome(status, payload)?;
            Ok(output)
        })
    };
    result
}

fn has_value(env: *mut c_void, handle: Gc<HashObject>, needle: Value) -> RubyResult<bool> {
    let result = any_entry(handle, |entry| {
        elements_equal(env, entry.value, needle, Comparison::Equal)
    });
    result
}

fn is_subset(env: *mut c_void, subset: Gc<HashObject>, superset: *mut c_void, subset_size: usize, superset_size: usize, strict: bool) -> RubyResult<bool> {
    let result = if subset_size > superset_size || (strict && subset_size == superset_size) {
        Ok(false)
    } else {
        any_entry(subset, |entry| {
            let Some(other) = table_lookup(env, Value::from_bits(superset as u64), entry.key, false)? else {
                return Ok(true);
            };
            elements_equal(env, entry.value, other, Comparison::Equal)
                .map(|equal| !equal)
        })
        .map(|mismatch| !mismatch)
    };
    result
}

fn collect_entries(env: *mut c_void, handle: Gc<HashObject>, destination: *mut c_void, keys: bool) -> RubyResult<u64> {
    let block = unsafe { Block::new(env, core::ptr::null_mut()) };
    let mut index = 0;
    let result = unsafe {
        visit_entries(handle, |key, value| {
            store_value(destination, &block, index, if keys { key } else { value })?;
            index = index.wrapping_add(1);
            Ok(())
        })
    };
    result
}

fn select_keys(env: *mut c_void, source: Gc<HashObject>, destination: *mut c_void, args: *const c_void, count: usize, except: bool) -> RubyResult<u64> {
    let destination = Value::from_bits(destination as u64);
    let mut store = |key, value| store_entry(env, destination, key, value);
    let result = (|| {
        if except {
            visit_entries(source, &mut store)?;
        }
        let mut index = 0;
        while index < count {
            let key = unsafe { nat_rust_argument_value(args, index) };
            if except {
                delete_key(env, destination, key)?;
            } else if let Some(value) = table_lookup(env, Value::from_bits(source.as_ptr().cast::<c_void>() as u64), key, false)? {
                store(key, value)?;
            }
            index = index.wrapping_add(1);
        }
        Ok(0)
    })();
    result
}

fn hash_compare_equal(env: *mut c_void, left: Gc<HashObject>, right: *mut c_void, slot: *mut *const RecursionFrame, strict: bool) -> RubyResult<bool> {
    let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
    let result = unsafe {
        with_comparison(slot, left.as_ptr().cast::<c_void>(), right, comparison, |recursive| {
            if recursive {
                return Ok(true);
            }
            any_entry(left, |entry| {
                let Some(peer) = table_lookup(env, Value::from_bits(right as u64), entry.key, false)? else {
                    return Ok(true);
                };
                elements_equal(env, entry.value, peer, comparison)
                    .map(|equal| !equal)
            })
            .map(|mismatch| !mismatch)
        })
    };
    result
}

fn hash_digest(env: *mut c_void, handle: Gc<HashObject>, slot: *mut *const RecursionFrame) -> RubyResult<Value> {
    let result = unsafe {
        with_hashing(slot, handle.as_ptr().cast::<c_void>(), |recursive| {
            if recursive {
                return Ok(Value::NIL);
            }
            let component = |item| {
                if send_with_arguments(env, Value::from_bits(handle.as_ptr().cast::<c_void>() as u64), c"eql?", &[item])?.is_truthy() {
                    return Ok(None);
                }
                let value = value_hash(env, item)?;
                if value.is_nil() {
                    return Ok(None);
                }
                hash_as_i64(env, value).map(Some)
            };
            let mut digest = 10889;
            walk_entries(handle, |entry| {
                let value = component(entry.value)?;
                let key = component(entry.key)?;
                if value.is_some() || key.is_some() {
                    let mut entry = ORDERED_HASH_SEED;
                    if let Some(value) = value {
                        entry = append_hash(entry, value);
                    }
                    if let Some(key) = key {
                        entry = append_hash(entry, key);
                    }
                    digest ^= entry;
                }
                Ok(false)
            })?;
            box_hash(digest)
        })
    };
    result
}

pub(crate) enum HashTraversal {
    Each,
    DeleteIf,
    KeepIf,
}

fn iterate_method(env: *mut c_void, block: *mut c_void, handle: Gc<HashObject>, traversal: HashTraversal) -> RubyResult<Value> {
    let (name, pair_as_array, delete_truthy) = match traversal {
        HashTraversal::Each => (c"each", true, false),
        HashTraversal::DeleteIf => (c"delete_if", false, true),
        HashTraversal::KeepIf => (c"keep_if", false, false),
    };
    if block.is_null() {
        let owner = Value::from_bits(handle.as_ptr().cast::<c_void>() as u64);
        return crate::block::sized_enumerator(env, owner, name, &[], Some(hash_size_block), Value::NIL);
    }

    let mut block = unsafe { Block::new(env, block) };
    let result = (|| {
        let owner = Value::from_bits(handle.as_ptr().cast::<c_void>() as u64);
        if !pair_as_array {
            crate::assert_not_frozen(env, owner)?;
        }
        if !unsafe { handle.head().read() }.is_null() {
            iterate(handle, |key, value| {
                if pair_as_array {
                    let pair = array_pair(key, value)?;
                    block.run(&[pair])?;
                } else if block.run(&[key, value])?.is_truthy() == delete_truthy {
                    delete_key(env, owner, key)?;
                }
                Ok(())
            })?;
        }
        Ok(owner)
    })();
    result
}

fn hash_to_h(env: *mut c_void, block: *mut c_void, source: *mut c_void) -> RubyResult<Value> {
    if block.is_null() {
        return to_h_without_block(env, source);
    }

    let mut block = unsafe { Block::new(env, block) };
    let result = (|| {
        let result = create_hash()?;
        let handle = hash_of(env, Value::from_bits(source as u64))?;
        iterate(handle, |key, value| {
            let pair = block.run(&[key, value])?;
            let (key, value) = coerce_hash_pair(env, pair)?;
            store_entry(env, result, key, value)
        })?;
        Ok(result)
    })();
    result
}

pub(crate) fn merge(env: *mut c_void, block: &mut Block, receiver: Value, in_place: bool, args: *const c_void, count: usize) -> RubyResult<Value> {
    let result = (|| {
        let result = if in_place {
            receiver
        } else {
            unsafe { crate::object::duplicate_value(env, receiver) }?
        };
        crate::assert_not_frozen(env, result)?;

        let mut index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let hash = crate::value::coerce_value(env, argument, crate::value::ValueConversion::Hash)?;
            let source = hash_of(env, hash)?;
            let outcome = iterate(source, |key, incoming| {
                let value = if block.block.is_null() {
                    incoming
                } else if let Some(previous) = table_lookup(env, result, key, false)? {
                    block.run(&[key, previous, incoming])?
                } else {
                    incoming
                };
                store_entry(env, result, key, value)
            });
            // Keep the coerced Hash live while callbacks can run the collector.
            core::hint::black_box(source.as_ptr().cast::<c_void>());
            outcome?;
            index = index.wrapping_add(1);
        }
        Ok(result)
    })();
    result
}

impl HashDefault {
    /// # Safety
    ///
    /// The visitor and outcome slots must be valid.
    unsafe fn trace(&self, visitor: *mut c_void, payload: *mut u64) -> Status {
        let visit = |value: Value| {
            if value.is_nil() {
                return Ok(0);
            }
            let mut payload = 0;
            let status = unsafe { nat_rust_visit_value(visitor, value, &mut payload) };
            read_outcome(status, payload)
        };
        let result = visit(self.value).and_then(|_| visit(self.proc));
        unsafe { write_outcome(result, payload) }
    }
}

/// # Safety
///
/// Both keys and the environment must stay live across a Ruby call. The
/// caller has already matched the cached hashes. The exception slot must
/// be valid.
unsafe fn keys_match(
    env: *mut c_void,
    key: Value,
    entry_key: Value,
    ) -> RubyResult<bool> {
    if key.to_bits() == entry_key.to_bits() {
        return Ok(true);
    }
    Ok(crate::send_with_arguments(env, key, c"eql?", &[entry_key])?.is_truthy())
}

// The table and query remain live across Ruby callbacks. The offset is
// shared by all entries in the table, including entries added by a callback.
unsafe fn probe(
    table: *const HashTable,
    env: *mut c_void,
    key: Value,
    hash: usize,
    ) -> RubyResult<*mut c_void> {
    'restart: loop {
        if unsafe { (*table).len } == 0 {
            break;
        }
        let mut revision = unsafe { (*table).revision };
        let mut node = unsafe { (*table).bucket(hash).read() };
        while !node.is_null() {
            let links = entry_data(node);
            if unsafe { (*links).hash } == hash {
                let entry_key = unsafe { (*links).key };
                let matches = unsafe { keys_match(env, key, entry_key) }?;
                // Reacquire the bucket after changes made by Ruby.
                let current = unsafe { (*table).revision };
                if current != revision {
                    if unsafe { (*table).len } == 0 {
                        break 'restart;
                    }
                    let mut live = unsafe { (*table).bucket(hash).read() };
                    while !live.is_null() && live != node {
                        live = unsafe { (*entry_data(live)).bucket_next };
                    }
                    if live.is_null() {
                        continue 'restart;
                    }
                    revision = current;
                }
                if matches {
                    return Ok(node);
                }
            }
            node = unsafe { (*links).bucket_next };
        }
        break;
    }
    Ok(core::ptr::null_mut())
}

const HASH_KEY_KIND: u8 = 7;
const HASH_KEY_DATA_OFFSET: usize = 8;
const HASH_KEY_SIZE: usize = HASH_KEY_DATA_OFFSET + core::mem::size_of::<HashKeyData>();

extern "C" {
    fn nat_rust_heap_allocate(size: usize) -> *mut u8;
}

// A new HashKey cell, or null when the allocation fails. The caller holds
// the collector lock.
unsafe fn allocate_entry(key: Value, value: Value, hash: usize) -> *mut c_void {
    let cell = unsafe { nat_rust_heap_allocate(HASH_KEY_SIZE) };
    if cell.is_null() {
        return core::ptr::null_mut();
    }
    unsafe {
        cell.write(HASH_KEY_KIND);
        nat_rust_hash_key_init(cell.wrapping_add(HASH_KEY_DATA_OFFSET).cast(), key, value, hash);
    }
    cell.cast()
}

#[repr(C)]
struct HashData {
    key_list: *mut c_void,
    table: HashTable,
    iteration_depth: usize,
    is_ruby2_keywords_hash: bool,
    defaults: HashDefault,
}

const _: () = assert!(core::mem::size_of::<HashData>() == 80);

#[repr(C)]
struct HashObject {
    base: crate::object::RObject,
    data: HashData,
}

unsafe impl crate::object::ObjectType for HashObject {
    const TYPE: core::ffi::c_int = crate::object::HASH;
}

const _: () = assert!(core::mem::offset_of!(HashObject, data) == 48);
const _: () = assert!(core::mem::size_of::<HashObject>() == 48 + core::mem::size_of::<HashData>());

// Methods that touch the table or entry list take the collector's
// recursive lock, so a caller can hold an outer GcLock to make several
// calls atomic.
impl Gc<HashObject> {
    /// An empty Hash of class `klass`.
    fn allocate(klass: Value, compare_by_identity: bool) -> RubyResult<Self> {
        let hash = Self::allocate_cell(klass.to_bits() as *mut c_void)?;
        unsafe {
            hash.data().write(HashData {
                key_list: core::ptr::null_mut(),
                table: HashTable::empty(DEFAULT_BUCKETS, 0, compare_by_identity),
                iteration_depth: 0,
                is_ruby2_keywords_hash: false,
                defaults: HashDefault { value: Value::NIL, proc: Value::NIL },
            })
        };
        Ok(hash)
    }

    /// An empty Hash.
    fn create(compare_by_identity: bool) -> RubyResult<Self> {
        let class = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash) };
        Self::allocate(Value::from_bits(class as u64), compare_by_identity)
    }

    fn data(&self) -> *mut HashData {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).data) }
    }

    fn head(&self) -> *mut *mut c_void {
        unsafe { core::ptr::addr_of_mut!((*self.data()).key_list) }
    }

    fn table(&self) -> *mut HashTable {
        unsafe { core::ptr::addr_of_mut!((*self.data()).table) }
    }

    fn depth(&self) -> *mut usize {
        unsafe { core::ptr::addr_of_mut!((*self.data()).iteration_depth) }
    }

    fn len(&self) -> usize {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*self.table()).len }
    }

    fn compares_by_identity(&self) -> bool {
        unsafe { (*self.table()).compare_by_identity }
    }

    fn set_compare_by_identity(&self, enabled: bool) {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*self.table()).compare_by_identity = enabled };
    }

    fn iterating(&self) -> bool {
        (unsafe { self.depth().read() }) > 0
    }

    fn defaults(&self) -> HashDefault {
        unsafe { (*self.data()).defaults }
    }

    fn set_defaults(&self, defaults: HashDefault) {
        unsafe { (*self.data()).defaults = defaults };
    }

    fn set_default(&self, value: Value) {
        self.set_defaults(HashDefault { value, proc: Value::NIL });
    }

    fn set_default_proc(&self, proc: Value) {
        unsafe { (*self.data()).defaults.proc = proc };
    }

    fn is_ruby2_keywords(&self) -> bool {
        unsafe { (*self.data()).is_ruby2_keywords_hash }
    }

    fn set_ruby2_keywords(&self, flag: bool) {
        unsafe { (*self.data()).is_ruby2_keywords_hash = flag };
    }

    fn key_hash(&self, env: *mut c_void, key: Value) -> RubyResult<usize> {
        if self.compares_by_identity() && !is_numeric(key) {
            // Mix the tagged identity word. It is the cell address for heap
            // objects and the identity itself for nil, true, and false.
            return Ok(identity_hash(key.to_bits()));
        }
        call_key_hash(env, key).map(|hash| hash as usize)
    }

    // The caller has ruled out an existing key under the lock.
    fn insert_new(&self, env: *mut c_void, key: Value, value: Value, hash: usize) -> RubyResult<()> {
        let _lock = crate::gc::GcLock::new();
        let entry = unsafe { allocate_entry(key, value, hash) };
        if entry.is_null() {
            return insert_error(env, true);
        }
        // Publish the bucket and insertion order together, without callbacks.
        if !unsafe { table_insert(self.table(), entry) } {
            return insert_error(env, true);
        }
        unsafe { link_key(self.head(), entry) };
        Ok(())
    }

    // The entry must belong to this table, under the lock.
    unsafe fn remove_entry(&self, entry: *mut c_void) {
        unsafe {
            table_remove(self.table(), entry);
            unlink_key(self.head(), entry);
        }
    }

    /// The value stored under `key`, removing the entry when `remove` is set.
    fn lookup(&self, env: *mut c_void, key: Value, remove: bool) -> RubyResult<Option<Value>> {
        let _lock = crate::gc::GcLock::new();
        let hash = self.key_hash(env, key)?;
        let entry = unsafe { probe(self.table(), env, key, hash) }?;
        if entry.is_null() {
            return Ok(None);
        }
        let value = unsafe { (*entry_data(entry)).value };
        if remove {
            unsafe { self.remove_entry(entry) };
        }
        Ok(Some(value))
    }

    /// Stores `value` under `key`, or with `only_if_absent` leaves an
    /// existing entry alone. Returns whether it inserted a new key.
    fn put(&self, env: *mut c_void, key: Value, value: Value, only_if_absent: bool) -> RubyResult<bool> {
        let _lock = crate::gc::GcLock::new();
        let hash = self.key_hash(env, key)?;
        let entry = unsafe { probe(self.table(), env, key, hash) }?;
        if !entry.is_null() {
            if !only_if_absent {
                unsafe { (*entry_data(entry)).value = value };
            }
            return Ok(false);
        }
        if self.iterating() {
            return insert_error(env, false).map(|()| false);
        }
        self.insert_new(env, key, value, hash)?;
        Ok(true)
    }

    fn clear(&self) {
        let _lock = crate::gc::GcLock::new();
        unsafe {
            let head = self.head().read();
            if !head.is_null() {
                clear_links(head);
            }
            (*self.table()).clear();
            self.head().write(core::ptr::null_mut());
        }
    }

    /// Removes entries with nil values; true when any were removed.
    fn compact_in_place(&self) -> bool {
        let _lock = crate::gc::GcLock::new();
        let mut node = unsafe { self.head().read() };
        let mut changed = false;
        while !node.is_null() {
            // Resolve the successor while this entry still belongs to the list.
            let next = unsafe { next_key(self.head().read(), node) };
            if unsafe { (*entry_data(node)).value }.is_nil() {
                unsafe { self.remove_entry(node) };
                changed = true;
            }
            node = next;
        }
        changed
    }

    fn reserve(&self, entries: usize) -> bool {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*self.table()).reserve(entries) }
    }

    /// Copies `source`'s entries into this Hash, which has none of its keys.
    fn copy_entries_from(&self, env: *mut c_void, source: Self, omit_nil: bool) -> RubyResult<()> {
        let _lock = crate::gc::GcLock::new();
        walk_entries(source, |entry| {
            if !omit_nil || !entry.value.is_nil() {
                self.insert_new(env, entry.key, entry.value, entry.hash)?;
            }
            Ok(false)
        })?;
        Ok(())
    }

    /// Rehashes every entry into a fresh table, installed only after all
    /// Ruby calls succeed.
    fn rebuild(&self, env: *mut c_void, compare_by_identity: bool) -> RubyResult<()> {
        let _lock = crate::gc::GcLock::new();
        let scratch = Self::create(compare_by_identity)?;
        iterate(*self, |key, value| store_entry(env, scratch.value(), key, value))?;
        unsafe {
            let old_head = self.head().read();
            if !old_head.is_null() {
                clear_links(old_head);
            }
            move_table(self.table(), scratch.table());
            self.head().write(scratch.head().read());
            scratch.head().write(core::ptr::null_mut());
        }
        Ok(())
    }
}

fn hash_of(env: *mut c_void, hash: Value) -> RubyResult<Gc<HashObject>> {
    match Gc::<HashObject>::from_value(hash) {
        Some(hash) => Ok(hash),
        None => {
            use crate::errors::{raise, Part};
            raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(hash), Part::Text(b" (expected Hash)")])
        }
    }
}

/// An empty Hash of class `klass`.
pub(crate) fn construct_hash(klass: Value) -> RubyResult<Value> {
    Gc::<HashObject>::allocate(klass, false).map(|hash| hash.value())
}

/// # Safety
///
/// `object` is a Hash being destroyed by the collector.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { core::ptr::addr_of_mut!((*object.cast::<HashObject>()).data.table).drop_in_place() };
}

/// # Safety
///
/// `object` is a live Hash. The visitor and outcome slots must be valid.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &(*object.cast::<HashObject>()).data };
    let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.key_list as u64), payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { data.defaults.trace(visitor, payload) }
}

// Reads the cursor through memory so the conservative stack scan keeps
// seeing the entry while Ruby callbacks run.
fn live_entry(cursor: &*mut c_void) -> *mut c_void {
    core::hint::black_box(*cursor)
}

fn is_numeric(key: Value) -> bool {
    let kind = crate::object::type_of(key);
    kind == crate::object::FLOAT || kind == crate::object::INTEGER
}

fn call_key_hash(env: *mut c_void, key: Value) -> RubyResult<u64> {
    let hash = crate::send_with_arguments(env, key, c"hash", &[])?;
    let hash = crate::value::coerce_value(env, hash, crate::value::ValueConversion::Integer)?;
    if let Some(number) = hash.as_fixnum() {
        return Ok(number as u64);
    }
    // A Bignum hash folds its magnitude into one word.
    let mut folded: u64 = 0;
    let mut index = crate::integer_methods::magnitude_bits(hash);
    while index > 0 {
        index = index.wrapping_sub(1);
        folded = folded.rotate_left(1) ^ u64::from(crate::integer_methods::magnitude_bit(hash, index));
    }
    Ok(folded)
}

fn insert_error(env: *mut c_void, out_of_memory: bool) -> RubyResult<()> {
    use crate::errors::{raise, Part};
    if out_of_memory {
        raise(env, c"NoMemoryError", &[Part::Text(b"failed to allocate memory")])
    } else {
        raise(env, c"RuntimeError", &[Part::Text(b"can't add a new key into hash during iteration")])
    }
}

// The hash must be a live HashObject across callbacks.
unsafe fn fetch(
    hash: *mut c_void,
    block: &mut Block,
    key: Value,
    default_value: Option<Value>,
) -> RubyResult<Value> {
    let has_block = !block.block.is_null();
    if has_block && default_value.is_some() {
        block.warn_overrides_default()?;
    }

    if let Some(value) = table_lookup(block.env, Value::from_bits(hash as u64), key, false)? {
        return Ok(value);
    }
    if has_block {
        return block.run(&[key]);
    }
    if let Some(value) = default_value {
        return Ok(value);
    }

    key_error(block.env, hash, key)
}

pub(crate) fn hash_ref(env: *mut c_void, hash: Value, key: Value) -> RubyResult<Value> {
    let result = (|| {
        if let Some(value) = table_lookup(env, hash, key, false)? {
            return Ok(value);
        }

        send_with_arguments(env, hash, c"default", &[key])
    })();
    result
}

fn hash_default(env: *mut c_void, hash: Value, key: Option<Value>) -> RubyResult<Value> {
    let defaults = hash_of(env, hash)?.defaults();
    let result = if defaults.proc.is_nil() {
        Ok(defaults.value)
    } else if let Some(key) = key {
        crate::proc_object::call_proc_values(env, defaults.proc, &[hash, key])
    } else {
        Ok(Value::NIL)
    };
    result
}

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

fn traverse_method(env: *mut c_void, hash: Value, block: *mut c_void, traversal: HashTraversal) -> RubyResult<Value> {
    let handle = hash_of(env, hash)?;
    iterate_method(env, block, handle, traversal)
}

fn recursion_slot() -> *mut *const RecursionFrame {
    unsafe { nat_rust_fiber_recursion_slot() }.cast()
}

crate::rust_method::rust_method!(nat_rust_hash_each, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::Each));
crate::rust_method::rust_method!(nat_rust_hash_delete_if, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::DeleteIf));
crate::rust_method::rust_method!(nat_rust_hash_keep_if, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::KeepIf));
crate::rust_method::rust_method!(nat_rust_hash_hash, |env, h, _, _, _| {
    let handle = hash_of(env, h)?;
    hash_digest(env, handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_hash_value_p, |env, h, args, _, _| {
    let handle = hash_of(env, h)?;
    Ok(Value::from_bool(has_value(env, handle, args.get(0))?))
});
crate::rust_method::rust_method!(nat_rust_hash_inspect_method, |env, h, _, _, _| {
    let handle = hash_of(env, h)?;
    hash_inspect(env, handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_hash_fetch_values_method, |env, h, args, _, b| {
    let mut block = unsafe { Block::new(env, b) };
    let hash = h.to_bits() as *mut c_void;
    unsafe { fetch_values(args.frame(), args.len(), &mut block, |block, key| fetch(hash, block, key, None)) }
});
crate::rust_method::rust_method!(nat_rust_hash_merge_method, |env, h, args, _, b| {
    { let mut block = unsafe { Block::new(env, b) }; merge(env, &mut block, h, false, args.frame(), args.len()) }
});
crate::rust_method::rust_method!(nat_rust_hash_update, |env, h, args, _, b| {
    { let mut block = unsafe { Block::new(env, b) }; merge(env, &mut block, h, true, args.frame(), args.len()) }
});

/// The number of entries, or 0 for anything but a Hash.
pub(crate) fn hash_len(hash: Value) -> usize {
    Gc::<HashObject>::from_value(hash).map_or(0, |hash| hash.len())
}

fn hash_pointer(hash: Value) -> *mut c_void {
    hash.to_bits() as *mut c_void
}

fn subset_method(env: *mut c_void, hash: Value, other: Value, reverse: bool, strict: bool) -> RubyResult<Value> {
    let operand = crate::value::coerce_value(env, other, crate::value::ValueConversion::Hash)?;
    let (subset, superset) = if reverse { (operand, hash) } else { (hash, operand) };
    let handle = hash_of(env, subset)?;
    Ok(Value::from_bool(is_subset(env, handle, hash_pointer(superset), hash_len(subset), hash_len(superset), strict)?))
}

fn equal_method(env: *mut c_void, hash: Value, other: Value, strict: bool) -> RubyResult<Value> {
    let other_type = crate::object::type_of(other);
    if other_type != crate::object::HASH || hash_len(hash) != hash_len(other) {
        return Ok(Value::from_bool(false));
    }
    let handle = hash_of(env, hash)?;
    Ok(Value::from_bool(hash_compare_equal(env, handle, hash_pointer(other), recursion_slot(), strict)?))
}

fn select_method(env: *mut c_void, hash: Value, args: &crate::rust_method::MethodArgs, except: bool) -> RubyResult<Value> {
    let handle = hash_of(env, hash)?;
    let result = Gc::<HashObject>::create(handle.compares_by_identity())?.value();
    select_keys(env, handle, hash_pointer(result), args.frame(), args.len(), except)?;
    Ok(result)
}

pub(crate) fn entries_method(env: *mut c_void, hash: Value, keys: bool) -> RubyResult<Value> {
    let (_, result) = crate::array_object::ArrayHandle::create(hash_len(hash))?;
    let handle = hash_of(env, hash)?;
    collect_entries(env, handle, result.to_bits() as *mut c_void, keys)?;
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_hash_lt, |env, h, args, _, _| subset_method(env, h, args.get(0), false, true));
crate::rust_method::rust_method!(nat_rust_hash_lte, |env, h, args, _, _| subset_method(env, h, args.get(0), false, false));
crate::rust_method::rust_method!(nat_rust_hash_gt, |env, h, args, _, _| subset_method(env, h, args.get(0), true, true));
crate::rust_method::rust_method!(nat_rust_hash_gte, |env, h, args, _, _| subset_method(env, h, args.get(0), true, false));
crate::rust_method::rust_method!(nat_rust_hash_eq, |env, h, args, _, _| equal_method(env, h, args.get(0), false));
crate::rust_method::rust_method!(nat_rust_hash_eql, |env, h, args, _, _| equal_method(env, h, args.get(0), true));
crate::rust_method::rust_method!(nat_rust_hash_except, |env, h, args, _, _| select_method(env, h, &args, true));
crate::rust_method::rust_method!(nat_rust_hash_slice, |env, h, args, _, _| select_method(env, h, &args, false));
crate::rust_method::rust_method!(nat_rust_hash_keys, |env, h, _, _, _| entries_method(env, h, true));
crate::rust_method::rust_method!(nat_rust_hash_values, |env, h, _, _, _| entries_method(env, h, false));
crate::rust_method::rust_method!(nat_rust_hash_fetch_method, |env, h, args, _, b| {
    let fallback = if args.len() > 1 { Some(args.get(1)) } else { None };
    let mut block = unsafe { Block::new(env, b) };
    unsafe { fetch(hash_pointer(h), &mut block, args.get(0), fallback) }
});
crate::rust_method::rust_method!(nat_rust_hash_default, |env, h, args, _, _| {
    let key = if args.len() > 0 { Some(args.get(0)) } else { None };
    hash_default(env, h, key)
});
crate::rust_method::rust_method!(nat_rust_hash_default_proc_method, |env, h, _, _, _| Ok(hash_of(env, h)?.defaults().proc));
crate::rust_method::rust_method!(nat_rust_hash_to_h_method, |env, h, _, _, b| hash_to_h(env, b, hash_pointer(h)));
crate::rust_method::rust_method!(nat_rust_hash_ref_method, |env, h, args, _, _| hash_ref(env, h, args.get(0)));
crate::rust_method::rust_method!(nat_rust_hash_size, |_, h, _, _, _| Ok(Value::from_fixnum(hash_len(h) as i64)));
crate::rust_method::rust_method!(nat_rust_hash_empty_p, |_, h, _, _, _| Ok(Value::from_bool(hash_len(h) == 0)));
crate::rust_method::rust_method!(nat_rust_hash_compare_by_identity_p, |_, h, _, _, _| Ok(Value::from_bool(compares_by_identity(h))));
crate::rust_method::rust_method!(nat_rust_hash_to_hash, |_, h, _, _, _| Ok(h));

/// Inserts `value` under `key` unless the key is already present, keeping
/// the key as given. Returns whether it inserted.
pub(crate) fn put_if_absent(env: *mut c_void, hash: Value, key: Value, value: Value) -> RubyResult<bool> {
    hash_of(env, hash)?.put(env, key, value, true)
}

/// The value stored under `key`, removing the entry when `remove` is set.
pub(crate) fn lookup_entry(env: *mut c_void, hash: Value, key: Value, remove: bool) -> RubyResult<Option<Value>> {
    hash_of(env, hash)?.lookup(env, key, remove)
}

/// Whether `key` is present, removing it when `remove` is set.
pub(crate) fn lookup_key(env: *mut c_void, hash: Value, key: Value, remove: bool) -> RubyResult<bool> {
    lookup_entry(env, hash, key, remove).map(|value| value.is_some())
}

/// A copy of a Hash for dup and clone: its entries, default, and identity
/// comparison.
///
/// # Safety
///
/// `source` is a live Hash.
pub(crate) unsafe fn copy_hash(env: *mut c_void, source: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let original = hash_of(env, source)?;
    let klass = Value::from_bits(crate::object::value_class(source) as u64);
    let copy = Gc::<HashObject>::allocate(klass, original.compares_by_identity())?;
    unsafe { crate::object::nat_rust_copy_object_header(copy.as_ptr().cast(), source.to_bits() as *const c_void) };
    copy.set_defaults(original.defaults());
    copy.copy_entries_from(env, original, false)?;
    Ok(copy.value())
}

/// Whether a Hash compares keys by identity; false for anything else.
fn compares_by_identity(hash: Value) -> bool {
    Gc::<HashObject>::from_value(hash).is_some_and(|hash| hash.compares_by_identity())
}

fn iterating(hash: Value) -> bool {
    Gc::<HashObject>::from_value(hash).is_some_and(|hash| hash.iterating())
}

fn rebuild_hash(env: *mut c_void, hash: Value, compare_by_identity: bool) -> RubyResult<Value> {
    hash_of(env, hash)?.rebuild(env, compare_by_identity)?;
    Ok(hash)
}

crate::rust_method::rust_method!(nat_rust_hash_clear, |env, h, _, _, _| {
    crate::assert_not_frozen(env, h)?;
    hash_of(env, h)?.clear();
    Ok(h)
});
crate::rust_method::rust_method!(nat_rust_hash_compact_bang, |env, h, _, _, _| {
    crate::assert_not_frozen(env, h)?;
    Ok(if hash_of(env, h)?.compact_in_place() { h } else { Value::NIL })
});
crate::rust_method::rust_method!(nat_rust_hash_compare_by_identity, |env, h, _, _, _| {
    crate::assert_not_frozen(env, h)?;
    if compares_by_identity(h) {
        return Ok(h);
    }
    if iterating(h) {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"compare_by_identity during iteration");
    }
    rebuild_hash(env, h, true)
});
crate::rust_method::rust_method!(nat_rust_hash_rehash, |env, h, _, _, _| {
    crate::assert_not_frozen(env, h)?;
    if iterating(h) {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"rehash during iteration");
    }
    rebuild_hash(env, h, compares_by_identity(h))
});
crate::rust_method::rust_method!(nat_rust_hash_set_default_method, |env, h, args, _, _| {
    crate::assert_not_frozen(env, h)?;
    let value = args.get(0);
    hash_of(env, h)?.set_default(value);
    Ok(value)
});

pub(crate) fn new_hash() -> RubyResult<Value> {
    Gc::<HashObject>::create(false).map(|hash| hash.value())
}

pub(crate) fn table_lookup(env: *mut c_void, hash: Value, key: Value, remove: bool) -> RubyResult<Option<Value>> {
    let _lock = crate::gc::GcLock::new();
    hash_of(env, hash)?.lookup(env, key, remove)
}

crate::rust_method::rust_method!(nat_rust_hash_store, |env, h, args, _, _| {
    let value = args.get(1);
    store_entry(env, h, args.get(0), value)?;
    Ok(value)
});

// Hash#[]=: an unfrozen String key is stored as a frozen copy unless the
// hash compares by identity.
pub(crate) fn store_entry(env: *mut c_void, h: Value, mut key: Value, value: Value) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    crate::assert_not_frozen(env, h)?;
    let is_string = crate::object::type_of(key) == crate::object::STRING;
    if !compares_by_identity(h) && is_string && !crate::object::value_is_frozen(key) {
        key = unsafe { crate::object::duplicate_value(env, key) }?;
        unsafe { crate::object::nat_rust_freeze_object_data(crate::object::object_header(key.to_bits() as *const c_void)) };
    }
    hash_of(env, h)?.put(env, key, value, false)?;
    Ok(())
}

fn delete_key(env: *mut c_void, hash: Value, key: Value) -> RubyResult<()> {
    crate::assert_not_frozen(env, hash)?;
    table_lookup(env, hash, key, true).map(|_| ())
}

/// A copy of `hash` flagged as ruby2_keywords, so it passes as keywords.
pub(crate) fn ruby2_keywords_hash(env: *mut c_void, hash: Value) -> RubyResult<Value> {
    let copy = unsafe { crate::object::duplicate_value(env, hash) }?;
    hash_of(env, copy)?.set_ruby2_keywords(true);
    Ok(copy)
}

// The [key, value] that a to_h block returns, converted with to_ary.
fn coerce_hash_pair(env: *mut c_void, pair: Value) -> RubyResult<(Value, Value)> {
    use crate::errors::{raise, Part};
    let mut result = pair;
    if !crate::object::is_array(result) && crate::responds_to(env, result, c"to_ary")? {
        result = crate::value::coerce_value(env, result, crate::value::ValueConversion::Array)?;
    }
    let Some(array) = crate::array_object::ArrayHandle::from_value(result) else {
        return raise(env, c"TypeError", &[Part::Text(b"wrong element type "), Part::ClassOf(result), Part::Text(b" (expected array)")]);
    };
    if array.len() != 2 {
        return raise(env, c"ArgumentError", &[Part::Text(b"element has wrong array length (expected 2, was "), Part::Unsigned(array.len() as u64), Part::Text(b")")]);
    }
    Ok((array.get(0).unwrap_or(Value::NIL), array.get(1).unwrap_or(Value::NIL)))
}
crate::rust_method::rust_method!(nat_rust_hash_delete, |env, h, args, _, block| {
    crate::assert_not_frozen(env, h)?;
    if let Some(value) = table_lookup(env, h, args.get(0), true)? {
        return Ok(value);
    }
    if block.is_null() {
        return Ok(Value::NIL);
    }
    unsafe { Block::new(env, block) }.run(&[])
});
crate::rust_method::rust_method!(nat_rust_hash_key_p, |env, h, args, _, _| {
    Ok(Value::from_bool(table_lookup(env, h, args.get(0), false)?.is_some()))
});
crate::rust_method::rust_method!(nat_rust_hash_set_default_proc_method, |env, h, args, _, _| {
    crate::assert_not_frozen(env, h)?;
    let value = args.get(0);
    let hash = hash_of(env, h)?;
    if value.is_nil() {
        hash.set_default_proc(Value::NIL);
        return Ok(value);
    }
    let mut proc = value;
    if crate::responds_to(env, value, c"to_proc")? {
        proc = crate::send_with_arguments(env, value, c"to_proc", &[])?;
    }
    if crate::object::type_of(proc) != crate::object::PROC {
        let message = crate::format_start(c"wrong default_proc type ")?;
        let class = crate::send_with_arguments(env, proc, c"class", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Proc)")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    let lambda = crate::send_with_arguments(env, proc, c"lambda?", &[])?.is_truthy();
    let arity = crate::send_with_arguments(env, proc, c"arity", &[])?;
    if lambda && arity.as_fixnum() != Some(2) {
        let message = crate::format_start(c"default_proc takes two arguments (2 for ")?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, arity, c"to_s", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c")")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    hash.set_default_proc(proc);
    Ok(value)
});

fn copy_entries(env: *mut c_void, source: Value, destination: Value, omit_nil: bool) -> RubyResult<()> {
    hash_of(env, destination)?.copy_entries_from(env, hash_of(env, source)?, omit_nil)
}

crate::rust_method::rust_method!(nat_rust_hash_compact, |env, h, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    let source = hash_of(env, h)?;
    let result = Gc::<HashObject>::create(source.compares_by_identity())?;
    result.set_defaults(source.defaults());
    result.copy_entries_from(env, source, true)?;
    Ok(result.value())
});
crate::rust_method::rust_method!(nat_rust_hash_replace, |env, h, args, _, _| {
    crate::assert_not_frozen(env, h)?;
    let other = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::Hash)?;
    if other.to_bits() == h.to_bits() {
        return Ok(h);
    }
    let _lock = crate::gc::GcLock::new();
    let (receiver, source) = (hash_of(env, h)?, hash_of(env, other)?);
    receiver.clear();
    receiver.set_compare_by_identity(source.compares_by_identity());
    receiver.copy_entries_from(env, source, false)?;
    receiver.set_defaults(source.defaults());
    Ok(h)
});
crate::rust_method::rust_method!(nat_rust_hash_initialize, |env, h, args, keywords, block| {
    crate::assert_not_frozen(env, h)?;
    if let Some(capacity) = keywords.get(0) {
        let size = crate::value::coerce_value(env, capacity, crate::value::ValueConversion::Integer)?;
        let Some(size) = size.as_fixnum() else {
            return crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'");
        };
        if size > 0 {
            if !hash_of(env, h)?.reserve(size as usize) {
                return crate::integer_methods::integer_error(env, c"NoMemoryError", c"failed to allocate memory");
            }
        }
    }
    if !block.is_null() {
        if args.len() > 0 {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"wrong number of arguments (given 1, expected 0)");
        }
        let proc = crate::proc_object::proc_from_block(block, false)?;
        hash_of(env, h)?.set_default_proc(proc);
    } else {
        let value = if args.len() > 0 { args.get(0) } else { Value::NIL };
        hash_of(env, h)?.set_default(value);
    }
    Ok(h)
});

fn hash_argument(env: *mut c_void, value: Value) -> RubyResult<Value> {
    if crate::object::type_of(value) == crate::object::HASH {
        return Ok(value);
    }
    let message = crate::format_start(c"")?;
    let class = crate::send_with_arguments(env, value, c"class", &[])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" can't be coerced into Hash")?])?;
    let error = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

crate::rust_method::rust_method!(nat_rust_hash_square_new, |env, class, args, _, _| {
    use crate::object::{type_of, ARRAY, HASH};
    if args.len() == 1 {
        let mut value = args.get(0);
        if type_of(value) != HASH && crate::responds_to(env, value, c"to_hash")? {
            value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Hash)?;
        }
        if type_of(value) == HASH {
            let identity = compares_by_identity(value);
            let result = Gc::<HashObject>::allocate(class, identity)?.value();
            copy_entries(env, value, result, false)?;
            if identity {
                rebuild_hash(env, result, false)?;
            }
            return Ok(result);
        }
        if type_of(value) != ARRAY && crate::responds_to(env, value, c"to_ary")? {
            value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Array)?;
        }
        if type_of(value) == ARRAY {
            let result = Gc::<HashObject>::allocate(class, false)?.value();
            let rows = value;
            construct_pairs(env, hash_pointer(result), rows)?;
            return Ok(result);
        }
    }
    if args.len() % 2 != 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"odd number of arguments for Hash");
    }
    let result = Gc::<HashObject>::allocate(class, false)?.value();
    construct_flat(env, hash_pointer(result), args.len(), |index| unsafe { nat_rust_argument_value(args.frame(), index) })?;
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash_p, |env, _, args, _, _| {
    let hash = hash_argument(env, args.get(0))?;
    Ok(Value::from_bool(hash_of(env, hash)?.is_ruby2_keywords()))
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash, |env, _, args, _, _| {
    let hash = hash_argument(env, args.get(0))?;
    let copy = unsafe { crate::object::duplicate_value(env, hash) }?;
    hash_of(env, copy)?.set_ruby2_keywords(true);
    Ok(copy)
});

fn hash_invalid_pair_type<T>(env: *mut c_void, pair: Value, index: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    let parts = [Part::Text(b"wrong element type "), Part::Describe(pair), Part::Text(b" at "), Part::Integer(index as i64), Part::Text(b" (expected array)")];
    raise(env, c"ArgumentError", &parts)
}

fn hash_invalid_pair_size<T>(env: *mut c_void, size: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"invalid number of elements ("), Part::Integer(size as i64), Part::Text(b" for 1..2)")])
}

// How Hash#inspect shows a key or value. Symbol keys become labels
// (`key: value`), quoted when the name needs it.
fn render_inspection(env: *mut c_void, item: Value, key: bool, label: &mut bool) -> RubyResult<Value> {
    *label = key && crate::object::type_of(item) == crate::object::SYMBOL;
    if *label {
        let inspected = send_with_arguments(env, item, c"inspect", &[])?;
        let pointer = inspected.to_bits() as *mut c_void;
        let length = unsafe { crate::string_object::string_length_at(pointer) };
        if length > 1 && unsafe { crate::string_object::string_bytes_address(pointer).add(1).read() } == b'"' {
            return crate::string_object::copy_string_span(pointer, 1, length.wrapping_sub(1));
        }
        return send_with_arguments(env, item, c"to_s", &[]);
    }
    let mut rendered = send_with_arguments(env, item, c"inspect", &[])?;
    if crate::object::is_string(rendered) {
        return Ok(rendered);
    }
    rendered = if crate::responds_to(env, rendered, c"to_s")? {
        send_with_arguments(env, rendered, c"to_s", &[])?
    } else {
        crate::format_start(c"?")?
    };
    if !crate::object::is_string(rendered) {
        rendered = crate::kernel_module::default_inspect(env, rendered)?;
    }
    Ok(rendered)
}

// Hash#to_h without a block: the receiver, or a plain Hash copy of a
// subclass instance.
fn to_h_without_block(env: *mut c_void, source: *mut c_void) -> RubyResult<Value> {
    let source = Value::from_bits(source as u64);
    let base = Value::from_bits(unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash) } as u64);
    if crate::object::real_class(source).to_bits() == base.to_bits() {
        return Ok(source);
    }
    let copy = crate::object::copy_cell(env, source)?;
    crate::object::set_class(copy, base);
    Ok(copy)
}

fn key_error(env: *mut c_void, hash: *mut c_void, key: Value) -> RubyResult<Value> {
    let message = crate::format_start(c"key not found: ")?;
    let inspected = send_with_arguments(env, key, c"inspect", &[])?;
    send_with_arguments(env, message, c"<<", &[inspected])?;
    let options = create_hash()?;
    store_entry(env, options, crate::value::intern_method_name(c"receiver")?, Value::from_bits(hash as u64))?;
    store_entry(env, options, crate::value::intern_method_name(c"key")?, key)?;
    let arguments = [message, options];
    let source = crate::args::ArgsSource::tagged(&arguments);
    let frame = unsafe { crate::args::Args::push(&source, arguments.len(), true) }?;
    let class = crate::top_level_constant(env, c"KeyError")?;
    let exception = crate::send_frame(env, class, c"new", &frame)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

unsafe extern "C" fn hash_size_block(_: *mut c_void, hash: Value, _: Value, payload: *mut u64) -> Status {
    unsafe { payload.write(Value::from_nonnegative_fixnum(hash_len(hash)).to_bits()) };
    Status::Ok
}
