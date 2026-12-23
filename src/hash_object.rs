use crate::array_object::{array_pair, fetch_values, store_value, ArrayObject};
use crate::object::Gc;
use crate::send_with_arguments;
use crate::value::identity_hash;
use crate::{
    box_hash, elements_equal, hash_as_i64, nat_rust_visit_cell, nat_rust_visit_value, value_hash, with_comparison, with_hashing,
    with_inspection, Block, Comparison, RubyResult, Status, Value, ORDERED_HASH_SEED,
};
use alloc::vec::Vec;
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
    prev: Option<HashKeyRef>,
    next: Option<HashKeyRef>,
    bucket_next: Option<HashKeyRef>,
    hash: usize,
    removed: bool,
    key: Value,
    value: Value,
}

const _: () = assert!(core::mem::size_of::<HashKeyData>() <= 56);
const _: () = assert!(core::mem::align_of::<HashKeyData>() <= 8);

fn entry_data(node: HashKeyRef) -> *mut HashKeyData {
    unsafe { core::ptr::addr_of_mut!((*node.as_ptr()).data) }
}

// A copy of an entry's fields. Callbacks can change entries, so callers
// re-read rather than holding a reference.
fn entry(node: HashKeyRef) -> HashKeyData {
    unsafe { *entry_data(node) }
}

// Changes an entry's fields. `change` must not touch other entries.
fn update(node: HashKeyRef, change: impl FnOnce(&mut HashKeyData)) {
    change(unsafe { &mut *entry_data(node) });
}

/// # Safety
///
/// The initialized entry, visitor, and both outcome slots must be valid.
pub(crate) unsafe fn nat_rust_hash_trace_entry(data: *const HashKeyData, visitor: *mut c_void) {
    let data = unsafe { *data };
    unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(data.prev)) };
    unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(data.next)) };
    unsafe { nat_rust_visit_value(visitor, data.key) };
    unsafe { nat_rust_visit_value(visitor, data.value) }
}

// Appends an unlinked node to the circular insertion-order list.
fn link_key(head: &mut Option<HashKeyRef>, node: HashKeyRef) {
    let Some(first) = *head else {
        update(node, |links| {
            links.prev = Some(node);
            links.next = Some(node);
        });
        *head = Some(node);
        return;
    };
    let last = entry(first).prev.unwrap_or(first);
    update(node, |links| {
        links.prev = Some(last);
        links.next = Some(first);
    });
    update(last, |links| links.next = Some(node));
    update(first, |links| links.prev = Some(node));
}

// Marks every node in the list removed and unlinks it.
fn clear_links(head: HashKeyRef) {
    let mut node = head;
    loop {
        let next = entry(node).next;
        update(node, |links| {
            links.removed = true;
            links.prev = None;
            links.next = None;
        });
        match next {
            Some(next) if next != head => node = next,
            _ => break,
        }
    }
}

// Inline and compact entries stay in insertion order. Iteration that
// can call Ruby promotes them to stable, linked cells in the buckets.
enum HashStorage {
    Inline([HashEntry; INLINE_ENTRIES]),
    Compact(Vec<HashEntry>),
    Buckets(Vec<Option<HashKeyRef>>),
}

pub(crate) struct HashTable {
    storage: HashStorage,
    capacity: usize,
    len: usize,
    revision: usize,
    compare_by_identity: bool,
}

const _: () = assert!(core::mem::align_of::<HashTable>() <= 8);
const DEFAULT_BUCKETS: usize = 32;
const INLINE_ENTRIES: usize = 2;
const EMPTY_ENTRY: HashEntry = HashEntry { key: Value::NIL, value: Value::NIL, hash: 0 };
pub(crate) const SMALL_HASH_LIMIT: usize = 8;
const MAX_BUCKETS: usize = (isize::MAX as usize) / core::mem::size_of::<*mut c_void>();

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
        Self { storage: HashStorage::Inline([EMPTY_ENTRY; INLINE_ENTRIES]), capacity, len: 0, revision, compare_by_identity }
    }

    fn small(&self) -> Option<&[HashEntry]> {
        match &self.storage {
            HashStorage::Inline(entries) => Some(&entries[..self.len]),
            HashStorage::Compact(entries) => Some(entries),
            HashStorage::Buckets(_) => None,
        }
    }

    fn small_mut(&mut self) -> Option<&mut [HashEntry]> {
        match &mut self.storage {
            HashStorage::Inline(entries) => Some(&mut entries[..self.len]),
            HashStorage::Compact(entries) => Some(entries),
            HashStorage::Buckets(_) => None,
        }
    }

    fn push_small(&mut self, entry: HashEntry) -> bool {
        match &mut self.storage {
            HashStorage::Inline(entries) if self.len < entries.len() => entries[self.len] = entry,
            HashStorage::Inline(entries) => {
                let mut compact = Vec::new();
                if compact.try_reserve(entries.len() + 1).is_err() {
                    return false;
                }
                compact.extend_from_slice(entries);
                compact.push(entry);
                self.storage = HashStorage::Compact(compact);
            }
            HashStorage::Compact(entries) if self.len < SMALL_HASH_LIMIT => {
                if entries.try_reserve(1).is_err() {
                    return false;
                }
                entries.push(entry);
            }
            _ => return false,
        }
        self.len += 1;
        self.modified();
        true
    }

    fn truncate_small(&mut self, len: usize) {
        match &mut self.storage {
            HashStorage::Inline(entries) => entries[len..self.len].fill(EMPTY_ENTRY),
            HashStorage::Compact(entries) => entries.truncate(len),
            HashStorage::Buckets(_) => crate::abort(),
        }
        self.len = len;
        self.modified();
    }

    fn remove_small(&mut self, index: usize) -> Option<Value> {
        let entries = self.small_mut()?;
        let old = entries.get(index)?.value;
        entries.copy_within(index + 1.., index);
        self.truncate_small(self.len - 1);
        Some(old)
    }

    fn buckets(&self) -> &[Option<HashKeyRef>] {
        match &self.storage {
            HashStorage::Buckets(buckets) => buckets,
            _ => &[],
        }
    }

    fn bucket_mut(&mut self, hash: usize) -> &mut Option<HashKeyRef> {
        let index = self.bucket_index(hash);
        let HashStorage::Buckets(buckets) = &mut self.storage else { crate::abort() };
        &mut buckets[index]
    }

    fn modified(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn resize(&mut self, capacity: usize) -> bool {
        if !self.buckets().is_empty() && capacity == self.capacity {
            return true;
        }
        let mut buckets = Vec::new();
        let mut tails: Vec<Option<HashKeyRef>> = Vec::new();
        if buckets.try_reserve_exact(capacity).is_err() || tails.try_reserve_exact(capacity).is_err() {
            return false;
        }
        buckets.resize(capacity, None);
        tails.resize(capacity, None);
        // Append each chain in order so comparisons within a bucket keep the
        // old scan order, including chains that merge on shrink.
        for &head in self.buckets() {
            let mut node = head;
            while let Some(current) = node {
                let links = entry(current);
                node = links.bucket_next;
                let index = links.hash & capacity.wrapping_sub(1);
                update(current, |links| links.bucket_next = None);
                match tails[index] {
                    Some(tail) => update(tail, |links| links.bucket_next = Some(current)),
                    None => buckets[index] = Some(current),
                }
                tails[index] = Some(current);
            }
        }
        self.storage = HashStorage::Buckets(buckets);
        self.capacity = capacity;
        true
    }

    fn bucket_index(&self, hash: usize) -> usize {
        hash & self.capacity.wrapping_sub(1)
    }

    fn bucket(&self, hash: usize) -> Option<HashKeyRef> {
        self.buckets().get(self.bucket_index(hash)).copied().flatten()
    }
}

// Moves `source`'s table into `destination`, leaving `source` empty.
fn move_table(destination: &mut HashTable, source: &mut HashTable) {
    let empty = HashTable::empty(DEFAULT_BUCKETS, source.revision.wrapping_add(1), source.compare_by_identity);
    let mut moved = core::mem::replace(source, empty);
    moved.revision = destination.revision.wrapping_add(1);
    *destination = moved;
}

impl HashTable {
    // The entries must already be unlinked.
    fn clear(&mut self) {
        let empty = HashTable::empty(self.capacity, self.revision.wrapping_add(1), self.compare_by_identity);
        *self = empty;
    }

    /// Grows the buckets for `entries`. False when that's too many.
    fn reserve(&mut self, entries: usize) -> bool {
        let Some(capacity) = bucket_capacity(entries) else { return false };
        if self.buckets().is_empty() {
            self.capacity = capacity;
        } else if capacity > self.capacity {
            if !self.resize(capacity) {
                return false;
            }
            self.modified();
        }
        true
    }
}

// Adds a node that isn't in the table to the end of its bucket.
fn table_insert(table: &mut HashTable, node: HashKeyRef) -> bool {
    if table.buckets().is_empty() {
        if !table.resize(table.capacity) {
            return false;
        }
    } else if table.len > (table.capacity >> 2).wrapping_mul(3) {
        let Some(capacity) = bucket_capacity(table.len) else { return false };
        if !table.resize(capacity) {
            return false;
        }
    }
    update(node, |links| links.bucket_next = None);
    let head = table.bucket_mut(entry(node).hash);
    match *head {
        None => *head = Some(node),
        Some(mut tail) => {
            while let Some(next) = entry(tail).bucket_next {
                tail = next;
            }
            update(tail, |links| links.bucket_next = Some(node));
        }
    }
    table.len = table.len.wrapping_add(1);
    table.modified();
    true
}

// Removes a node that is in the table.
fn table_remove(table: &mut HashTable, node: HashKeyRef) {
    let head = table.bucket_mut(entry(node).hash);
    let after = entry(node).bucket_next;
    if *head == Some(node) {
        *head = after;
    } else {
        let mut previous = *head;
        while let Some(current) = previous {
            let next = entry(current).bucket_next;
            if next == Some(node) {
                update(current, |links| links.bucket_next = after);
                break;
            }
            previous = next;
        }
    }
    update(node, |links| links.bucket_next = None);
    table.len = table.len.wrapping_sub(1);
    table.modified();
    if table.len < table.capacity >> 2 {
        if let Some(capacity) = bucket_capacity(table.len) {
            table.resize(capacity);
        }
    }
}

// Removes a node from the circular insertion-order list. Removed entries
// keep their forward links so a cursor on one can still advance.
fn unlink_key(head: &mut Option<HashKeyRef>, node: HashKeyRef) {
    let links = entry(node);
    update(node, |links| links.removed = true);
    let (Some(next), Some(prev)) = (links.next, links.prev) else { return };
    if next == node {
        update(node, |links| {
            links.prev = None;
            links.next = None;
        });
        *head = None;
        return;
    }
    if *head == Some(node) {
        *head = Some(next);
    } else if Some(next) == *head {
        // A cursor at the old tail is finished when that entry is removed.
        update(node, |links| links.next = None);
    }
    update(prev, |links| links.next = Some(next));
    update(next, |links| links.prev = Some(prev));
}

// The next live node after a cursor, which may itself have been removed.
fn next_key(head: Option<HashKeyRef>, node: HashKeyRef) -> Option<HashKeyRef> {
    let mut current = entry(node);
    loop {
        let next = current.next?;
        if Some(next) == head && !current.removed {
            return None;
        }
        current = entry(next);
        if !current.removed {
            return Some(next);
        }
    }
}

// Blocks insertion of new keys while it's alive.
struct HashIteration(Gc<HashObject>);

impl HashIteration {
    fn enter(hash: Gc<HashObject>) -> Self {
        hash.access().with_leaf(|| {
            let depth = hash.depth();
            unsafe { depth.write(depth.read().wrapping_add(1)) };
        });
        Self(hash)
    }
}

impl Drop for HashIteration {
    fn drop(&mut self) {
        self.0.access().with_leaf(|| {
            let depth = self.0.depth();
            unsafe { depth.write(depth.read().wrapping_sub(1)) };
        });
        core::hint::black_box(self.0);
    }
}

/// A compact entry, also used to snapshot linked entries during a walk.
#[derive(Clone, Copy)]
struct HashEntry {
    key: Value,
    value: Value,
    hash: usize,
}

pub(crate) fn create_hash() -> RubyResult<Value> {
    Gc::<HashObject>::create(false).map(|hash| hash.value())
}

pub(crate) fn construct_flat(
    env: crate::env::EnvRef,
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

fn construct_pairs(env: crate::env::EnvRef, destination: *mut c_void, rows: Value) -> RubyResult<u64> {
    let result = (|| {
        let destination = Value::from_bits(destination as u64);
        let Some(rows) = Gc::<ArrayObject>::from_value(rows) else {
            return hash_invalid_pair_type(env, rows, 0);
        };
        let mut index = 0;
        while let Some(pair) = rows.get(index) {
            let Some(pair_array) = Gc::<ArrayObject>::from_value(pair) else {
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

pub(crate) fn each_entry(env: crate::env::EnvRef, hash: Value, visit: impl FnMut(Value, Value) -> RubyResult<()>) -> RubyResult<()> {
    iterate(hash_of(env, hash)?, visit).map(|_| ())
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
    if hash.read_table(|table| table.len != 0 && table.small().is_some()) {
        hash.expand()?;
    }
    // Copy each entry under the same guard as writers. Never retain the
    // borrow across a Ruby callback, which can delete the current key.
    let mut node = hash.read_table(|_| hash.first());
    while let Some(current) = live_entry(&node) {
        let data = hash.read_table(|_| entry(current));
        if matches(HashEntry { key: data.key, value: data.value, hash: data.hash })? {
            return Ok(true);
        }
        let Some(previous) = live_entry(&node) else { break };
        node = hash.read_table(|_| next_key(hash.first(), previous));
    }
    Ok(false)
}

fn any_entry(hash: Gc<HashObject>, matches: impl FnMut(HashEntry) -> RubyResult<bool>) -> RubyResult<bool> {
    let _iteration = HashIteration::enter(hash);
    walk_entries(hash, matches)
}

fn hash_inspect(env: crate::env::EnvRef, handle: Gc<HashObject>, slot: crate::RecursionSlot) -> RubyResult<Value> {
    let result = {
        with_inspection(slot, handle.as_ptr().cast::<c_void>(), |recursive| {
            let prefix = if recursive { c"{...}" } else { c"{" };
            let output = crate::string_from_cstr(prefix, false)?;
            if recursive {
                return Ok(output);
            }

            let mut first = true;
            let _iteration = HashIteration::enter(handle);
            walk_entries(handle, |entry| {
                let mut label = false;
                let key = render_inspection(env, entry.key, true, &mut label)?;
                let prefix: &[u8] = if first { b"" } else { b", " };
                let separator: &[u8] = if label { b": " } else { b" => " };
                crate::append_parts(output, prefix, key, separator)?;
                first = false;

                let value = render_inspection(env, entry.value, false, &mut label)?;
                crate::append_parts(output, b"", value, b"")?;
                Ok(false)
            })?;
            crate::append_parts(output, b"}", Value::NIL, b"")?;
            Ok(output)
        })
    };
    result
}

fn has_value(env: crate::env::EnvRef, handle: Gc<HashObject>, needle: Value) -> RubyResult<bool> {
    let result = any_entry(handle, |entry| elements_equal(env, entry.value, needle, Comparison::Equal));
    result
}

fn is_subset(
    env: crate::env::EnvRef,
    subset: Gc<HashObject>,
    superset: *mut c_void,
    subset_size: usize,
    superset_size: usize,
    strict: bool,
) -> RubyResult<bool> {
    let result = if subset_size > superset_size || (strict && subset_size == superset_size) {
        Ok(false)
    } else {
        any_entry(subset, |entry| {
            let Some(other) = table_lookup(env, Value::from_bits(superset as u64), entry.key, false)? else {
                return Ok(true);
            };
            elements_equal(env, entry.value, other, Comparison::Equal).map(|equal| !equal)
        })
        .map(|mismatch| !mismatch)
    };
    result
}

fn collect_entries(env: crate::env::EnvRef, handle: Gc<HashObject>, destination: *mut c_void, keys: bool) -> RubyResult<u64> {
    let block = Block::empty(env);
    let mut index = 0;
    let result = visit_entries(handle, |key, value| {
        store_value(destination, &block, index, if keys { key } else { value })?;
        index = index.wrapping_add(1);
        Ok(())
    });
    result
}

fn select_keys(
    env: crate::env::EnvRef,
    source: Gc<HashObject>,
    destination: *mut c_void,
    args: crate::rust_method::MethodArgs,
    count: usize,
    except: bool,
) -> RubyResult<u64> {
    let destination = Value::from_bits(destination as u64);
    let mut store = |key, value| store_entry(env, destination, key, value);
    let result = (|| {
        if except {
            visit_entries(source, &mut store)?;
        }
        let mut index = 0;
        while index < count {
            let key = args.get(index);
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

fn hash_compare_equal(
    env: crate::env::EnvRef,
    left: Gc<HashObject>,
    right: *mut c_void,
    slot: crate::RecursionSlot,
    strict: bool,
) -> RubyResult<bool> {
    let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
    let result = {
        with_comparison(slot, left.as_ptr().cast::<c_void>(), right, comparison, |recursive| {
            if recursive {
                return Ok(true);
            }
            any_entry(left, |entry| {
                let Some(peer) = table_lookup(env, Value::from_bits(right as u64), entry.key, false)? else {
                    return Ok(true);
                };
                elements_equal(env, entry.value, peer, comparison).map(|equal| !equal)
            })
            .map(|mismatch| !mismatch)
        })
    };
    result
}

fn hash_digest(env: crate::env::EnvRef, handle: Gc<HashObject>, slot: crate::RecursionSlot) -> RubyResult<Value> {
    let result = {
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
            let mut digest = 10889u64;
            walk_entries(handle, |entry| {
                let value = component(entry.value)?;
                let key = component(entry.key)?;
                if value.is_some() || key.is_some() {
                    let mut entry = ORDERED_HASH_SEED as u64;
                    if let Some(value) = value {
                        entry = identity_hash(entry ^ value as u64) as u64;
                    }
                    if let Some(key) = key {
                        entry = identity_hash(entry ^ key as u64) as u64;
                    }
                    // Addition keeps the digest order-independent without canceling identical entries' hashes.
                    digest = digest.wrapping_add(entry);
                }
                Ok(false)
            })?;
            box_hash(digest as i64)
        })
    };
    result
}

pub(crate) enum HashTraversal {
    Each,
    EachKey,
    EachValue,
    DeleteIf,
    KeepIf,
}

fn iterate_method(env: crate::env::EnvRef, block: crate::Block<'_>, handle: Gc<HashObject>, traversal: HashTraversal) -> RubyResult<Value> {
    let name = match traversal {
        HashTraversal::Each => c"each",
        HashTraversal::EachKey => c"each_key",
        HashTraversal::EachValue => c"each_value",
        HashTraversal::DeleteIf => c"delete_if",
        HashTraversal::KeepIf => c"keep_if",
    };
    if block.is_null() {
        let owner = Value::from_bits(handle.as_ptr().cast::<c_void>() as u64);
        return crate::block::sized_enumerator(env, owner, name, &[], Some(hash_size_block), Value::NIL);
    }

    let result = (|| {
        let owner = Value::from_bits(handle.as_ptr().cast::<c_void>() as u64);
        if matches!(traversal, HashTraversal::DeleteIf | HashTraversal::KeepIf) {
            crate::assert_not_frozen(env, owner)?;
        }
        if handle.len() != 0 {
            iterate(handle, |key, value| {
                match traversal {
                    HashTraversal::Each => {
                        block.run(&[array_pair(key, value)?])?;
                    }
                    HashTraversal::EachKey => {
                        block.run(&[key])?;
                    }
                    HashTraversal::EachValue => {
                        block.run(&[value])?;
                    }
                    HashTraversal::DeleteIf | HashTraversal::KeepIf => {
                        let delete_truthy = matches!(traversal, HashTraversal::DeleteIf);
                        if block.run(&[key, value])?.is_truthy() == delete_truthy {
                            delete_key(env, owner, key)?;
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(owner)
    })();
    result
}

fn hash_to_h(env: crate::env::EnvRef, block: crate::Block<'_>, source: *mut c_void) -> RubyResult<Value> {
    if block.is_null() {
        return to_h_without_block(env, source);
    }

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

pub(crate) fn merge(
    env: crate::env::EnvRef,
    block: &Block,
    receiver: Value,
    in_place: bool,
    args: crate::rust_method::MethodArgs,
    count: usize,
) -> RubyResult<Value> {
    let result = (|| {
        let result = if in_place { receiver } else { crate::object::duplicate_value(env, receiver)? };
        crate::assert_not_frozen(env, result)?;

        let mut index = 0;
        while index < count {
            let argument = args.get(index);
            let hash = crate::value::coerce_value(env, argument, crate::value::ValueConversion::Hash)?;
            let source = hash_of(env, hash)?;
            let outcome = iterate(source, |key, incoming| {
                let value = if block.block.is_none() {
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
    unsafe fn trace(&self, visitor: *mut c_void) {
        unsafe { nat_rust_visit_value(visitor, self.value) };
        unsafe { nat_rust_visit_value(visitor, self.proc) };
    }
}

// A native comparison cannot call Ruby or invalidate the compact table.
fn builtin_keys_match(key: Value, other: Value) -> Option<bool> {
    if key.to_bits() == other.to_bits() {
        return Some(true);
    }
    if crate::object::is_string(key) && crate::object::is_string(other) {
        let string = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::String);
        if crate::object::dispatch_class(key) == string && crate::object::dispatch_class(other) == string {
            return Some(crate::string_object::nat_rust_string_eql(key.to_bits() as *mut c_void, other));
        }
    }
    if crate::object::type_of(key) == crate::object::SYMBOL && crate::object::type_of(other) == crate::object::SYMBOL {
        return Some(false);
    }
    None
}

fn keys_match(env: crate::env::EnvRef, key: Value, entry_key: Value) -> RubyResult<bool> {
    if let Some(matched) = builtin_keys_match(key, entry_key) {
        return Ok(matched);
    }
    Ok(crate::send_with_arguments(env, key, c"eql?", &[entry_key])?.is_truthy())
}

// Finds the entry for `key`. Callbacks from `eql?` can change the table, so
// the bucket is re-checked after each one.
fn probe(object: &Gc<HashObject>, env: crate::env::EnvRef, key: Value, hash: usize) -> RubyResult<Option<HashKeyRef>> {
    let table_len = || object.with_table(|table| table.len);
    let table_revision = || object.with_table(|table| table.revision);
    let table_bucket = || object.with_table(|table| table.bucket(hash));
    'restart: loop {
        if table_len() == 0 {
            break;
        }
        let mut revision = table_revision();
        let mut node = table_bucket();
        while let Some(current) = node {
            let links = entry(current);
            if links.hash == hash {
                let matches = keys_match(env, key, links.key)?;
                let now = table_revision();
                if now != revision {
                    if table_len() == 0 {
                        break 'restart;
                    }
                    let mut live = table_bucket();
                    while let Some(candidate) = live {
                        if candidate == current {
                            break;
                        }
                        live = entry(candidate).bucket_next;
                    }
                    if live.is_none() {
                        continue 'restart;
                    }
                    revision = now;
                }
                if matches {
                    return Ok(Some(current));
                }
            }
            node = entry(current).bucket_next;
        }
        break;
    }
    Ok(None)
}

const HASH_KEY_KIND: u8 = 7;
#[repr(C)]
pub(crate) struct HashKeyCell {
    header: crate::gc::CellHeader,
    data: HashKeyData,
}

unsafe impl crate::gc::CellType for HashKeyCell {
    const KIND: u8 = HASH_KEY_KIND;
}

pub(crate) type HashKeyRef = crate::gc::CellRef<HashKeyCell>;

const _: () = assert!(core::mem::offset_of!(HashKeyCell, data) == 8);

fn allocate_entry(key: Value, value: Value, hash: usize, borrow: Option<&crate::gc::StorageBorrow<'_>>) -> Option<HashKeyRef> {
    crate::gc::try_allocate_cell(borrow, |node: *mut HashKeyCell| {
        let data = HashKeyData { prev: None, next: None, bucket_next: None, hash, removed: false, key, value };
        unsafe { core::ptr::addr_of_mut!((*node).data).write(data) };
    })
}

#[repr(C)]
struct HashData {
    key_list: Option<HashKeyRef>,
    table: HashTable,
    iteration_depth: usize,
    access: crate::gc::StorageLock,
    is_ruby2_keywords_hash: bool,
    defaults: HashDefault,
}

#[repr(C)]
struct HashObject {
    base: crate::object::RObject,
    data: HashData,
}

unsafe impl crate::object::ObjectType for HashObject {
    const TYPE: core::ffi::c_int = crate::object::HASH;
}

// Keep small hashes in the 184-byte GC size class.
const _: () = assert!(core::mem::size_of::<HashObject>() <= 184);
const _: () = assert!(core::mem::offset_of!(HashObject, data) == 48);
const _: () = assert!(core::mem::size_of::<HashObject>() == 48 + core::mem::size_of::<HashData>());

// Methods that touch the table or entry list take the collector's
// recursive lock, so a caller can hold an outer GcLock to make several
// calls atomic.
impl Gc<HashObject> {
    /// An empty Hash of class `klass`.
    fn allocate(klass: Value, compare_by_identity: bool) -> RubyResult<Self> {
        let data = HashData {
            key_list: None,
            table: HashTable::empty(DEFAULT_BUCKETS, 0, compare_by_identity),
            iteration_depth: 0,
            access: crate::gc::StorageLock::new(),
            is_ruby2_keywords_hash: false,
            defaults: HashDefault { value: Value::NIL, proc: Value::NIL },
        };
        Self::allocate_initialized(klass, |hash| unsafe { hash.data().write(data) })
    }

    /// An empty Hash.
    fn create(compare_by_identity: bool) -> RubyResult<Self> {
        let class = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash);
        Self::allocate(Value::from_bits(class as u64), compare_by_identity)
    }

    fn data(&self) -> *mut HashData {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).data) }
    }

    fn head(&self) -> *mut Option<HashKeyRef> {
        unsafe { core::ptr::addr_of_mut!((*self.data()).key_list) }
    }

    fn first(&self) -> Option<HashKeyRef> {
        unsafe { *self.head() }
    }

    fn set_first(&self, node: Option<HashKeyRef>) {
        unsafe { *self.head() = node };
    }

    fn access(&self) -> &crate::gc::StorageLock {
        unsafe { &(*self.data()).access }
    }

    fn lock_table(&self) -> crate::gc::SharedStorage<'_> {
        self.access().scoped(self.value())
    }

    // No callbacks or collection under a local borrow. A matching
    // digest with a different key may need eql?, so retry under lock.
    fn local_entry(&self, key: Value, store: Option<Value>, remove: bool) -> Option<Option<Value>> {
        let access = self.access();
        let hash = crate::kernel_module::builtin_hash(key)? as usize;
        let guard = access.try_local()?;
        let table = unsafe { &mut *self.table() };
        if table.compare_by_identity {
            return None;
        }
        if store.is_none() && !remove {
            let candidate = if let Some(entries) = table.small() {
                entries.iter().find(|entry| entry.hash == hash).copied()
            } else {
                let mut node = table.bucket(hash);
                let mut found = None;
                while let Some(current) = node {
                    let data = entry(current);
                    if data.hash == hash {
                        found = Some(HashEntry { key: data.key, value: data.value, hash });
                        break;
                    }
                    node = data.bucket_next;
                }
                found
            };
            drop(guard);
            let Some(candidate) = candidate else { return Some(None) };
            // Only copied Values survive the borrow. A collision, subclass
            // or custom comparison retries through the full lookup.
            return builtin_keys_match(key, candidate.key)?.then_some(Some(candidate.value));
        }
        if table.small().is_none() {
            let value = store?;
            let mut node = table.bucket(hash);
            while let Some(current) = node {
                let data = entry(current);
                if data.hash == hash {
                    if data.key.to_bits() != key.to_bits() {
                        return None;
                    }
                    update(current, |links| links.value = value);
                    return Some(Some(data.value));
                }
                node = data.bucket_next;
            }
            if self.iterating() {
                return None;
            }
            // A local allocation miss must retry after releasing the
            // table. No callback or collection can observe half a link.
            let node = allocate_entry(key, value, hash, Some(&guard))?;
            if !table_insert(table, node) {
                return None;
            }
            self.with_list(|head| link_key(head, node));
            return Some(None);
        }
        let entries = table.small_mut()?;
        if let Some(index) = entries.iter().position(|entry| entry.hash == hash) {
            if entries[index].key.to_bits() != key.to_bits() {
                return None;
            }
            let old = entries[index].value;
            if let Some(value) = store {
                entries[index].value = value;
            } else if remove {
                table.remove_small(index)?;
            }
            return Some(Some(old));
        }
        if let Some(value) = store {
            if self.iterating() || !table.push_small(HashEntry { key, value, hash }) {
                return None;
            }
        }
        Some(None)
    }

    // Lends the table to `change`, which must not run Ruby code.
    fn with_table<R>(&self, change: impl FnOnce(&mut HashTable) -> R) -> R {
        change(unsafe { &mut *self.table() })
    }

    // Lends the insertion-order list head to `change`, which must not run
    // Ruby code.
    fn with_list<R>(&self, change: impl FnOnce(&mut Option<HashKeyRef>) -> R) -> R {
        change(unsafe { &mut *self.head() })
    }

    fn table(&self) -> *mut HashTable {
        unsafe { core::ptr::addr_of_mut!((*self.data()).table) }
    }

    fn depth(&self) -> *mut usize {
        unsafe { core::ptr::addr_of_mut!((*self.data()).iteration_depth) }
    }

    fn read_table<R>(&self, read: impl FnOnce(&HashTable) -> R) -> R {
        let result = if let Some(_guard) = self.access().try_local() {
            read(unsafe { &*self.table() })
        } else {
            let _lock = self.lock_table();
            read(unsafe { &*self.table() })
        };
        core::hint::black_box(self.value());
        result
    }

    fn len(&self) -> usize {
        self.read_table(|table| table.len)
    }

    fn compares_by_identity(&self) -> bool {
        self.read_table(|table| table.compare_by_identity)
    }

    fn set_compare_by_identity(&self, enabled: bool) {
        let _lock = self.lock_table();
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

    fn key_hash(&self, env: crate::env::EnvRef, key: Value) -> RubyResult<usize> {
        if self.compares_by_identity() && !is_numeric(key) {
            // Mix the tagged identity word. It is the cell address for heap
            // objects and the identity itself for nil, true, and false.
            return Ok(identity_hash(key.to_bits()));
        }
        call_key_hash(env, key).map(|hash| hash as usize)
    }

    // A compact lookup can resolve a miss or an identical key directly.
    // A hash collision may call Ruby, so use stable cells before comparing.
    fn small_index(&self, key: Value, hash: usize) -> Option<Option<usize>> {
        self.with_table(|table| {
            let entries = table.small()?;
            for (index, entry) in entries.iter().enumerate() {
                if entry.hash == hash && builtin_keys_match(key, entry.key)? {
                    return Some(Some(index));
                }
            }
            Some(None)
        })
    }

    // Iteration and comparisons can run Ruby callbacks. Materialize the
    // compact entries as stable cells before exposing cursors to them.
    fn expand(&self) -> RubyResult<()> {
        let _lock = self.lock_table();
        let Some(mut table) = self.with_table(|table| {
            table.small()?;
            Some(HashTable::empty(table.capacity, table.revision, table.compare_by_identity))
        }) else {
            return Ok(());
        };
        table.storage = HashStorage::Buckets(Vec::new());
        let mut head = None;
        let mut index = 0usize;
        while let Some(data) = self.with_table(|source| source.small().and_then(|entries| entries.get(index).copied())) {
            let node = allocate_entry(data.key, data.value, data.hash, None);
            // Keep the old entries and the new cell chain visible across GC.
            core::hint::black_box(self.as_ptr());
            core::hint::black_box(&head);
            let Some(node) = node else { return crate::errors::raise_no_memory() };
            if !table_insert(&mut table, node) {
                return crate::errors::raise_no_memory();
            }
            link_key(&mut head, node);
            index = index.wrapping_add(1);
        }
        self.with_table(|current| *current = table);
        self.set_first(head);
        Ok(())
    }

    // The caller has ruled out an existing key under the lock.
    fn insert_new(&self, env: crate::env::EnvRef, key: Value, value: Value, hash: usize) -> RubyResult<()> {
        let _lock = self.lock_table();
        let inserted = self.with_table(|table| table.push_small(HashEntry { key, value, hash }));
        if inserted {
            return Ok(());
        }
        self.expand()?;
        let Some(entry) = allocate_entry(key, value, hash, None) else {
            return insert_error(env, true);
        };
        // Publish the bucket and insertion order together, without callbacks.
        if !self.with_table(|table| table_insert(table, entry)) {
            return insert_error(env, true);
        }
        self.with_list(|head| link_key(head, entry));
        Ok(())
    }

    // The entry must belong to this table, under the lock.
    fn remove_entry(&self, entry: HashKeyRef) {
        self.with_table(|table| table_remove(table, entry));
        self.with_list(|head| unlink_key(head, entry));
    }

    /// The value stored under `key`, removing the entry when `remove` is set.
    fn lookup(&self, env: crate::env::EnvRef, key: Value, remove: bool) -> RubyResult<Option<Value>> {
        let result = self.local_entry(key, None, remove);
        core::hint::black_box(self.value());
        if let Some(value) = result {
            return Ok(value);
        }
        let _lock = self.lock_table();
        let hash = self.key_hash(env, key)?;
        if let Some(index) = self.small_index(key, hash) {
            return Ok(index.and_then(|index| {
                self.with_table(|table| if remove { table.remove_small(index) } else { table.small()?.get(index).map(|entry| entry.value) })
            }));
        }
        self.expand()?;
        let Some(entry) = probe(self, env, key, hash)? else {
            return Ok(None);
        };
        let value = self::entry(entry).value;
        if remove {
            self.remove_entry(entry);
        }
        Ok(Some(value))
    }

    /// Stores `value` under `key`, or with `only_if_absent` leaves an
    /// existing entry alone. Returns whether it inserted a new key.
    fn put(&self, env: crate::env::EnvRef, key: Value, value: Value, only_if_absent: bool) -> RubyResult<bool> {
        let _lock = self.lock_table();
        let hash = self.key_hash(env, key)?;
        if let Some(index) = self.small_index(key, hash) {
            if let Some(index) = index {
                if !only_if_absent {
                    self.with_table(|table| {
                        if let Some(entry) = table.small_mut().and_then(|entries| entries.get_mut(index)) {
                            entry.value = value;
                        }
                    });
                }
                return Ok(false);
            }
        } else {
            self.expand()?;
            if let Some(entry) = probe(self, env, key, hash)? {
                if !only_if_absent {
                    update(entry, |links| links.value = value);
                }
                return Ok(false);
            }
        }
        if self.iterating() {
            return insert_error(env, false).map(|()| false);
        }
        self.insert_new(env, key, value, hash)?;
        Ok(true)
    }

    fn clear(&self) {
        let _lock = self.lock_table();
        if let Some(head) = self.first() {
            clear_links(head);
        }
        self.with_table(HashTable::clear);
        self.set_first(None);
    }

    /// Removes entries with nil values; true when any were removed.
    fn compact_in_place(&self) -> bool {
        let _lock = self.lock_table();
        if let Some(changed) = self.with_table(|table| {
            let entries = table.small_mut()?;
            let mut kept = 0;
            for index in 0..entries.len() {
                if !entries[index].value.is_nil() {
                    entries[kept] = entries[index];
                    kept += 1;
                }
            }
            let changed = kept != entries.len();
            if changed {
                table.truncate_small(kept);
            }
            Some(changed)
        }) {
            return changed;
        }
        let mut node = self.first();
        let mut changed = false;
        while let Some(current) = node {
            // Resolve the successor while this entry still belongs to the list.
            node = next_key(self.first(), current);
            if entry(current).value.is_nil() {
                self.remove_entry(current);
                changed = true;
            }
        }
        changed
    }

    fn reserve(&self, entries: usize) -> bool {
        let _lock = self.lock_table();
        self.with_table(|table| table.reserve(entries))
    }

    /// Copies `source`'s entries into this Hash, which has none of its keys.
    fn copy_entries_from(&self, env: crate::env::EnvRef, source: Self, omit_nil: bool) -> RubyResult<()> {
        let _lock = self.lock_table();
        let _source = source.lock_table();
        if let Some(size) = source.with_table(|table| table.small().map(|entries| entries.len())) {
            for index in 0..size {
                let entry = source.with_table(|table| table.small().and_then(|entries| entries.get(index).copied()));
                if let Some(entry) = entry {
                    if !omit_nil || !entry.value.is_nil() {
                        self.insert_new(env, entry.key, entry.value, entry.hash)?;
                    }
                }
                core::hint::black_box(source.as_ptr());
            }
            return Ok(());
        }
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
    fn rebuild(&self, env: crate::env::EnvRef, compare_by_identity: bool) -> RubyResult<()> {
        let _lock = self.lock_table();
        let scratch = Self::create(compare_by_identity)?;
        iterate(*self, |key, value| store_entry(env, scratch.value(), key, value))?;
        if let Some(old_head) = self.first() {
            clear_links(old_head);
        }
        let _scratch = scratch.lock_table();
        scratch.with_table(|source| self.with_table(|destination| move_table(destination, source)));
        self.set_first(scratch.first());
        scratch.set_first(None);
        Ok(())
    }
}

fn hash_of(env: crate::env::EnvRef, hash: Value) -> RubyResult<Gc<HashObject>> {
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
/// The collector has exclusive access to this unreachable Hash.
pub(crate) unsafe fn has_inline_storage(object: *const c_void) -> bool {
    matches!(unsafe { &(*object.cast::<HashObject>()).data.table.storage }, HashStorage::Inline(_))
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
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let data = unsafe { &(*object.cast::<HashObject>()).data };
    if let Some(entries) = data.table.small() {
        for entry in entries {
            unsafe {
                crate::nat_rust_visit_value(visitor, entry.key);
                crate::nat_rust_visit_value(visitor, entry.value);
            }
        }
    }
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(crate::gc::cell_ptr(data.key_list) as u64)) };
    unsafe { data.defaults.trace(visitor) }
}

// Reads the cursor through memory so the conservative stack scan keeps
// seeing the entry while Ruby callbacks run.
fn live_entry(cursor: &Option<HashKeyRef>) -> Option<HashKeyRef> {
    core::hint::black_box(*cursor)
}

fn is_numeric(key: Value) -> bool {
    let kind = crate::object::type_of(key);
    kind == crate::object::FLOAT || kind == crate::object::INTEGER
}

fn call_key_hash(env: crate::env::EnvRef, key: Value) -> RubyResult<u64> {
    if let Some(hash) = crate::kernel_module::builtin_hash(key) {
        return Ok(hash as u64);
    }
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

fn insert_error(env: crate::env::EnvRef, out_of_memory: bool) -> RubyResult<()> {
    use crate::errors::{raise, Part};
    if out_of_memory {
        raise(env, c"NoMemoryError", &[Part::Text(b"failed to allocate memory")])
    } else {
        raise(env, c"RuntimeError", &[Part::Text(b"can't add a new key into hash during iteration")])
    }
}

// The hash must be a live HashObject across callbacks.
fn fetch(hash: *mut c_void, block: &Block, key: Value, default_value: Option<Value>) -> RubyResult<Value> {
    let has_block = !block.block.is_none();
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

pub(crate) fn hash_ref(env: crate::env::EnvRef, hash: Value, key: Value) -> RubyResult<Value> {
    let result = (|| {
        if let Some(value) = table_lookup(env, hash, key, false)? {
            return Ok(value);
        }

        send_with_arguments(env, hash, c"default", &[key])
    })();
    result
}

fn hash_default(env: crate::env::EnvRef, hash: Value, key: Option<Value>) -> RubyResult<Value> {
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

fn traverse_method(env: crate::env::EnvRef, hash: Value, block: crate::Block<'_>, traversal: HashTraversal) -> RubyResult<Value> {
    let handle = hash_of(env, hash)?;
    iterate_method(env, block, handle, traversal)
}

fn recursion_slot() -> crate::RecursionSlot {
    crate::RecursionSlot::current()
}

crate::rust_method::rust_method!(nat_rust_hash_each, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::Each));
crate::rust_method::rust_method!(nat_rust_hash_each_key, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::EachKey));
crate::rust_method::rust_method!(nat_rust_hash_each_value, |env, h, _, _, b| traverse_method(env, h, b, HashTraversal::EachValue));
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
crate::rust_method::rust_method!(nat_rust_hash_fetch_values_method, |_, h, args, _, block| {
    let hash = h.to_bits() as *mut c_void;
    fetch_values(args, args.len(), &block, |block, key| fetch(hash, block, key, None))
});
crate::rust_method::rust_method!(nat_rust_hash_merge_method, |env, h, args, _, block| { merge(env, &block, h, false, args, args.len()) });
crate::rust_method::rust_method!(nat_rust_hash_update, |env, h, args, _, block| { merge(env, &block, h, true, args, args.len()) });

/// The number of entries, or 0 for anything but a Hash.
pub(crate) fn hash_len(hash: Value) -> usize {
    Gc::<HashObject>::from_value(hash).map_or(0, |hash| hash.len())
}

fn hash_pointer(hash: Value) -> *mut c_void {
    hash.to_bits() as *mut c_void
}

fn subset_method(env: crate::env::EnvRef, hash: Value, other: Value, reverse: bool, strict: bool) -> RubyResult<Value> {
    let operand = crate::value::coerce_value(env, other, crate::value::ValueConversion::Hash)?;
    let (subset, superset) = if reverse { (operand, hash) } else { (hash, operand) };
    let handle = hash_of(env, subset)?;
    Ok(Value::from_bool(is_subset(env, handle, hash_pointer(superset), hash_len(subset), hash_len(superset), strict)?))
}

fn equal_method(env: crate::env::EnvRef, hash: Value, other: Value, strict: bool) -> RubyResult<Value> {
    let other_type = crate::object::type_of(other);
    if other_type != crate::object::HASH || hash_len(hash) != hash_len(other) {
        return Ok(Value::from_bool(false));
    }
    let handle = hash_of(env, hash)?;
    Ok(Value::from_bool(hash_compare_equal(env, handle, hash_pointer(other), recursion_slot(), strict)?))
}

fn select_method(env: crate::env::EnvRef, hash: Value, args: &crate::rust_method::MethodArgs, except: bool) -> RubyResult<Value> {
    let handle = hash_of(env, hash)?;
    let result = Gc::<HashObject>::create(handle.compares_by_identity())?.value();
    select_keys(env, handle, hash_pointer(result), *args, args.len(), except)?;
    Ok(result)
}

// Copy compact entries onto the caller's stack so they remain roots if
// constructing the result triggers a collection. No iterator is exposed.
pub(crate) fn small_entries(hash: Value, keys: bool, output: &mut [Value; SMALL_HASH_LIMIT]) -> Option<usize> {
    Gc::<HashObject>::from_value(hash)?.read_table(|table| {
        let entries = table.small()?;
        for (slot, entry) in output.iter_mut().zip(entries) {
            *slot = if keys { entry.key } else { entry.value };
        }
        Some(entries.len())
    })
}

pub(crate) fn entries_method(env: crate::env::EnvRef, hash: Value, keys: bool) -> RubyResult<Value> {
    let mut output = [Value::NIL; SMALL_HASH_LIMIT];
    if let Some(len) = small_entries(hash, keys, &mut output) {
        return Gc::<ArrayObject>::from_values(&output[..len]);
    }
    let handle = hash_of(env, hash)?;
    let (_, result) = Gc::<ArrayObject>::create(handle.len())?;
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
crate::rust_method::rust_method!(nat_rust_hash_fetch_method, |_, h, args, _, block| {
    let fallback = if args.len() > 1 { Some(args.get(1)) } else { None };
    fetch(hash_pointer(h), &block, args.get(0), fallback)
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
pub(crate) fn put_if_absent(env: crate::env::EnvRef, hash: Value, key: Value, value: Value) -> RubyResult<bool> {
    hash_of(env, hash)?.put(env, key, value, true)
}

/// The value stored under `key`, removing the entry when `remove` is set.
pub(crate) fn lookup_entry(env: crate::env::EnvRef, hash: Value, key: Value, remove: bool) -> RubyResult<Option<Value>> {
    hash_of(env, hash)?.lookup(env, key, remove)
}

/// Whether `key` is present, removing it when `remove` is set.
pub(crate) fn lookup_key(env: crate::env::EnvRef, hash: Value, key: Value, remove: bool) -> RubyResult<bool> {
    lookup_entry(env, hash, key, remove).map(|value| value.is_some())
}

/// A copy of a Hash for dup and clone: its entries, default, and identity
/// comparison.
pub(crate) fn copy_hash(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let original = hash_of(env, source)?;
    let klass = Value::from_bits(crate::object::value_class(source) as u64);
    let copy = Gc::<HashObject>::allocate(klass, original.compares_by_identity())?;
    crate::object::copy_object_header(copy.value(), source);
    copy.set_defaults(original.defaults());
    copy.copy_entries_from(env, original, false)?;
    Ok(copy.value())
}

/// Whether a Hash compares keys by identity; false for anything else.
fn compares_by_identity(hash: Value) -> bool {
    Gc::<HashObject>::from_value(hash).is_some_and(|hash| hash.compares_by_identity())
}

fn iterating(hash: Value) -> bool {
    Gc::<HashObject>::from_value(hash).is_some_and(|hash| hash.read_table(|_| hash.iterating()))
}

fn rebuild_hash(env: crate::env::EnvRef, hash: Value, compare_by_identity: bool) -> RubyResult<Value> {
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

pub(crate) fn table_lookup(env: crate::env::EnvRef, hash: Value, key: Value, remove: bool) -> RubyResult<Option<Value>> {
    hash_of(env, hash)?.lookup(env, key, remove)
}

crate::rust_method::rust_method!(nat_rust_hash_store, |env, h, args, _, _| {
    let value = args.get(1);
    store_entry(env, h, args.get(0), value)?;
    Ok(value)
});

// Hash#[]=: an unfrozen String key is stored as a frozen copy unless the
// hash compares by identity.
pub(crate) fn store_entry(env: crate::env::EnvRef, h: Value, mut key: Value, value: Value) -> RubyResult<()> {
    crate::assert_not_frozen(env, h)?;
    let handle = hash_of(env, h)?;
    let copy_key = crate::object::is_string(key) && !crate::object::value_is_frozen(key);
    if !copy_key && handle.local_entry(key, Some(value), false).is_some() {
        core::hint::black_box(h);
        return Ok(());
    }
    let _lock = handle.lock_table();
    if copy_key && !handle.compares_by_identity() {
        key = crate::object::duplicate_value(env, key)?;
        crate::object::freeze_object(key);
    }
    handle.put(env, key, value, false)?;
    Ok(())
}

fn delete_key(env: crate::env::EnvRef, hash: Value, key: Value) -> RubyResult<()> {
    crate::assert_not_frozen(env, hash)?;
    table_lookup(env, hash, key, true).map(|_| ())
}

/// A copy of `hash` flagged as ruby2_keywords, so it passes as keywords.
pub(crate) fn ruby2_keywords_hash(env: crate::env::EnvRef, hash: Value) -> RubyResult<Value> {
    let copy = copy_hash(env, hash)?;
    hash_of(env, copy)?.set_ruby2_keywords(true);
    Ok(copy)
}

pub(crate) fn is_ruby2_keywords_hash(value: Value) -> bool {
    Gc::<HashObject>::from_value(value).is_some_and(|hash| hash.is_ruby2_keywords())
}

// The [key, value] that a to_h block returns, converted with to_ary.
fn coerce_hash_pair(env: crate::env::EnvRef, pair: Value) -> RubyResult<(Value, Value)> {
    use crate::errors::{raise, Part};
    let mut result = pair;
    if !crate::object::is_array(result) && crate::responds_to(env, result, c"to_ary")? {
        result = crate::value::coerce_value(env, result, crate::value::ValueConversion::Array)?;
    }
    let Some(array) = Gc::<ArrayObject>::from_value(result) else {
        return raise(env, c"TypeError", &[Part::Text(b"wrong element type "), Part::ClassOf(result), Part::Text(b" (expected array)")]);
    };
    if array.len() != 2 {
        return raise(
            env,
            c"ArgumentError",
            &[Part::Text(b"element has wrong array length (expected 2, was "), Part::Unsigned(array.len() as u64), Part::Text(b")")],
        );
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
    block.run(&[])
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
        return crate::env::raise_exception(env, exception);
    }
    let lambda = crate::send_with_arguments(env, proc, c"lambda?", &[])?.is_truthy();
    let arity = crate::send_with_arguments(env, proc, c"arity", &[])?;
    if lambda && arity.as_fixnum() != Some(2) {
        let message = crate::format_start(c"default_proc takes two arguments (2 for ")?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, arity, c"to_s", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c")")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    hash.set_default_proc(proc);
    Ok(value)
});

fn copy_entries(env: crate::env::EnvRef, source: Value, destination: Value, omit_nil: bool) -> RubyResult<()> {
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
        let proc = crate::proc_object::proc_from_block(block.cell(), false)?;
        hash_of(env, h)?.set_default_proc(proc);
    } else {
        let value = if args.len() > 0 { args.get(0) } else { Value::NIL };
        hash_of(env, h)?.set_default(value);
    }
    Ok(h)
});

fn hash_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if crate::object::type_of(value) == crate::object::HASH {
        return Ok(value);
    }
    let message = crate::format_start(c"")?;
    let class = crate::send_with_arguments(env, value, c"class", &[])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[])?])?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" can't be coerced into Hash")?])?;
    let error = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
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
    construct_flat(env, hash_pointer(result), args.len(), |index| args.get(index))?;
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash_p, |env, _, args, _, _| {
    let hash = hash_argument(env, args.get(0))?;
    Ok(Value::from_bool(hash_of(env, hash)?.is_ruby2_keywords()))
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash, |env, _, args, _, _| {
    let hash = hash_argument(env, args.get(0))?;
    ruby2_keywords_hash(env, hash)
});

fn hash_invalid_pair_type<T>(env: crate::env::EnvRef, pair: Value, index: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    let parts = [
        Part::Text(b"wrong element type "),
        Part::Describe(pair),
        Part::Text(b" at "),
        Part::Integer(index as i64),
        Part::Text(b" (expected array)"),
    ];
    raise(env, c"ArgumentError", &parts)
}

fn hash_invalid_pair_size<T>(env: crate::env::EnvRef, size: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"invalid number of elements ("), Part::Integer(size as i64), Part::Text(b" for 1..2)")])
}

// How Hash#inspect shows a key or value. Symbol keys become labels
// (`key: value`), quoted when the name needs it.
fn render_inspection(env: crate::env::EnvRef, item: Value, key: bool, label: &mut bool) -> RubyResult<Value> {
    *label = key && crate::object::type_of(item) == crate::object::SYMBOL;
    if *label {
        let inspected = send_with_arguments(env, item, c"inspect", &[])?;
        let pointer = inspected.to_bits() as *mut c_void;
        let length = crate::string_object::string_length_at(pointer);
        if length > 1 && crate::string_object::with_string_bytes(pointer, |bytes| bytes.get(1) == Some(&b'"')) {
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
fn to_h_without_block(env: crate::env::EnvRef, source: *mut c_void) -> RubyResult<Value> {
    let source = Value::from_bits(source as u64);
    let base = Value::from_bits(crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash) as u64);
    if crate::object::real_class(source).to_bits() == base.to_bits() {
        return Ok(source);
    }
    let copy = crate::object::copy_cell(env, source)?;
    crate::object::set_class(copy, base);
    Ok(copy)
}

fn key_error(env: crate::env::EnvRef, hash: *mut c_void, key: Value) -> RubyResult<Value> {
    let message = crate::format_start(c"key not found: ")?;
    let inspected = send_with_arguments(env, key, c"inspect", &[])?;
    send_with_arguments(env, message, c"<<", &[inspected])?;
    let options = create_hash()?;
    store_entry(env, options, crate::value::intern_method_name(c"receiver")?, Value::from_bits(hash as u64))?;
    store_entry(env, options, crate::value::intern_method_name(c"key")?, key)?;
    let arguments = [message, options];
    let frame = crate::args::Args::push_values(&arguments, true)?;
    let class = crate::top_level_constant(env, c"KeyError")?;
    let exception = crate::send_frame(env, class, c"new", &frame)?;
    crate::env::raise_exception(env, exception)
}

extern "C" fn hash_size_block(_: crate::env::EnvRef, hash: Value, _: Value, payload: &mut u64) -> Status {
    *payload = Value::from_nonnegative_fixnum(hash_len(hash)).to_bits();
    Status::Ok
}

// The visitor returns true to stop. The C bridge holds the GC lock on entry
// and releases it around Ruby callbacks.
pub(crate) fn c_extension_foreach(
    env: crate::env::EnvRef,
    hash: Value,
    mut visit: impl FnMut(Value, Value) -> RubyResult<bool>,
) -> RubyResult<()> {
    any_entry(hash_of(env, hash)?, |entry| visit(entry.key, entry.value))?;
    Ok(())
}
