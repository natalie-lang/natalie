use crate::args::nat_rust_argument_value;
use crate::array_object::{array_pair, fetch_values, store_value, ArrayHandle};
use crate::value::identity_hash;
use crate::send_with_arguments;
use crate::{
    append_hash, box_hash, elements_equal, hash_as_i64, nat_rust_string_append_parts, nat_rust_string_create, nat_rust_visit_cell, nat_rust_visit_value,
    read_outcome, read_value_outcome, value_hash, with_comparison, with_hashing, with_inspection, write_outcome,
    write_value_outcome, Block, Comparison, RecursionFrame, RubyResult, Status, Value,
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

// A HashKey cell is a cell header (its kind) followed by this data. Rust
// allocates it; hash_object.hpp keeps a C++ handle class for the collector. The order links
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

unsafe fn key_data(node: *mut c_void, offset: usize) -> *mut HashKeyData {
    unsafe { node.cast::<u8>().add(offset).cast() }
}

// These entry points require initialized storage except when initializing it.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_key_init(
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

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_key_copy(
    destination: *mut HashKeyData,
    source: *const HashKeyData,
) {
    unsafe { destination.write(source.read()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_entry_key(data: *const HashKeyData) -> Value {
    unsafe { (*data).key }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_entry_value(data: *const HashKeyData) -> Value {
    unsafe { (*data).value }
}

/// # Safety
///
/// The initialized entry, visitor, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_trace_entry(
    data: *const HashKeyData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let prev = unsafe { (*data).prev };
    let next = unsafe { (*data).next };
    let key = unsafe { (*data).key };
    let value = unsafe { (*data).value };
    let status = unsafe { nat_rust_visit_cell(visitor, prev, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { nat_rust_visit_cell(visitor, next, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let status = unsafe { nat_rust_visit_value(visitor, key, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) }
}

/// # Safety
///
/// The head slot must contain a valid circular list or null. The new node
/// must be unlinked. The offset locates the links in every live node.
unsafe fn link_key(
    head: *mut *mut c_void,
    node: *mut c_void,
    data_offset: usize,
) {
    let first = unsafe { head.read() };
    let links = unsafe { key_data(node, data_offset) };
    if first.is_null() {
        unsafe {
            (*links).prev = node;
            (*links).next = node;
            head.write(node);
        }
        return;
    }

    let first_links = unsafe { key_data(first, data_offset) };
    let last = unsafe { (*first_links).prev };
    unsafe {
        (*links).prev = last;
        (*links).next = first;
        (*key_data(last, data_offset)).next = node;
        (*first_links).prev = node;
    }
}

/// # Safety
///
/// The head must belong to a live circular list with the given offset.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_clear_links(
    head: *mut c_void,
    data_offset: usize,
) {
    let mut node = head;
    loop {
        let links = unsafe { key_data(node, data_offset) };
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

// C++ owns the entries and serializes table access with the collector lock.
// The table owns only the bucket heads. Intrusive bucket links reuse entries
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

    unsafe fn resize(&mut self, capacity: usize, offset: usize) -> bool {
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
                    let links = unsafe { key_data(node, offset) };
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
                    let links = unsafe { key_data(node, offset) };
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

// These entry points use initialized inline storage except for init.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_init(table: *mut HashTable) {
    unsafe { table.write(HashTable::empty(DEFAULT_BUCKETS, 0, false)) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_drop(table: *mut HashTable) {
    unsafe { table.drop_in_place() };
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

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_clear(table: *mut HashTable) {
    let capacity = unsafe { (*table).capacity };
    let revision = unsafe { (*table).revision }.wrapping_add(1);
    let compare_by_identity = unsafe { (*table).compare_by_identity };
    unsafe {
        table.drop_in_place();
        table.write(HashTable::empty(capacity, revision, compare_by_identity));
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_len(table: *const HashTable) -> usize {
    unsafe { (*table).len }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_capacity(table: *const HashTable) -> usize {
    unsafe { (*table).capacity }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_compares_by_identity(
    table: *const HashTable,
) -> bool {
    unsafe { (*table).compare_by_identity }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_set_identity(
    table: *mut HashTable,
    enabled: bool,
) {
    unsafe { (*table).compare_by_identity = enabled };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_reserve(
    table: *mut HashTable,
    entries: usize,
    offset: usize,
) -> bool {
    let Some(capacity) = bucket_capacity(entries) else { return false };
    let table = unsafe { &mut *table };
    if table.buckets.is_null() {
        table.capacity = capacity;
    } else if capacity > table.capacity {
        if !unsafe { table.resize(capacity, offset) } {
            return false;
        }
        table.modified();
    }
    true
}

/// # Safety
///
/// The node must be live and absent from this table. All nodes use the same offset.
unsafe fn table_insert(
    table: *mut HashTable,
    node: *mut c_void,
    offset: usize,
) -> bool {
    let table = unsafe { &mut *table };
    if table.buckets.is_null() {
        if !unsafe { table.resize(table.capacity, offset) } {
            return false;
        }
    } else if table.len > (table.capacity >> 2).wrapping_mul(3) {
        let Some(capacity) = bucket_capacity(table.len) else { return false };
        if !unsafe { table.resize(capacity, offset) } {
            return false;
        }
    }
    let links = unsafe { key_data(node, offset) };
    let mut slot = unsafe { table.bucket((*links).hash) };
    while !unsafe { slot.read() }.is_null() {
        slot = unsafe { &raw mut (*key_data(slot.read(), offset)).bucket_next };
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
    offset: usize,
) {
    let table = unsafe { &mut *table };
    let links = unsafe { key_data(node, offset) };
    let mut slot = unsafe { table.bucket((*links).hash) };
    while unsafe { slot.read() } != node {
        slot = unsafe { &raw mut (*key_data(slot.read(), offset)).bucket_next };
    }
    unsafe {
        slot.write((*links).bucket_next);
        (*links).bucket_next = core::ptr::null_mut();
    }
    table.len = table.len.wrapping_sub(1);
    table.modified();
    if table.len < table.capacity >> 2 {
        if let Some(capacity) = bucket_capacity(table.len) {
            unsafe { table.resize(capacity, offset) };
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
    data_offset: usize,
) {
    let links = unsafe { key_data(node, data_offset) };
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
        (*key_data(prev, data_offset)).next = next;
        (*key_data(next, data_offset)).prev = prev;
    }
}

/// # Safety
///
/// The head may be null. The cursor and its linked nodes must stay live.
/// The offset locates the links in every node.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_next_key(
    head: *mut c_void,
    node: *mut c_void,
    data_offset: usize,
) -> *mut c_void {
    let mut links = unsafe { key_data(node, data_offset) };
    loop {
        let next = unsafe { (*links).next };
        if next.is_null() || (next == head && !unsafe { (*links).removed }) {
            return core::ptr::null_mut();
        }
        links = unsafe { key_data(next, data_offset) };
        if !unsafe { (*links).removed } {
            return next;
        }
    }
}

#[repr(C)]
pub(crate) struct HashIterationHandle {
    owner: *mut c_void,
    head: *const *mut c_void,
    depth: *mut usize,
    data_offset: usize,
}

struct HashIteration(*mut usize);

impl HashIteration {
    unsafe fn enter(depth: *mut usize) -> Self {
        unsafe { depth.write(depth.read().wrapping_add(1)) };
        Self(depth)
    }
}

impl Drop for HashIteration {
    fn drop(&mut self) {
        unsafe { self.0.write(self.0.read().wrapping_sub(1)) };
    }
}

extern "C" {
}

pub(crate) fn create_hash(native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_hash_new_with_identity(false, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

pub(crate) fn store_pair(
    env: *mut c_void, hash: Value, key: Value, value: Value, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_hash_store_pair(env, hash.to_bits() as *mut c_void, key, value, native_exception, &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

/// # Safety
///
/// The destination, environment, and argument frame must stay live across
/// Ruby callbacks. The frame has count elements and count is even. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_construct_args(
    env: *mut c_void,
    destination: *mut c_void,
    args: *const c_void,
    count: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = construct_flat(env, destination, count, native_exception, |index| {
        unsafe { nat_rust_argument_value(args, index) }
    });
    unsafe { write_outcome(result, payload) }
}

/// # Safety
///
/// The destination, environment, and input array must stay live across
/// Ruby callbacks. The array has count tagged words and count is even.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_construct_words(
    env: *mut c_void,
    destination: *mut c_void,
    words: *const Value,
    count: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = construct_flat(env, destination, count, native_exception, |index| {
        unsafe { words.add(index).read() }
    });
    unsafe { write_outcome(result, payload) }
}

fn construct_flat(
    env: *mut c_void,
    destination: *mut c_void,
    count: usize,
    native_exception: *mut c_void,
    read: impl Fn(usize) -> Value,
) -> RubyResult<u64> {
    let mut payload = 0;
    let mut index = 0;
    while index < count {
        let key = read(index);
        let value = read(index.wrapping_add(1));
        let status = unsafe {
            nat_rust_hash_store_pair(
                env, destination, key, value, native_exception, &mut payload,
            )
        };
        read_outcome(status, payload)?;
        index = index.wrapping_add(2);
    }
    Ok(0)
}

/// # Safety
///
/// The environment, destination, and Array word must stay live across
/// Ruby callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_construct_pairs(
    env: *mut c_void,
    destination: *mut c_void,
    rows: *const Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        let mut payload = 0;
        let rows = unsafe { rows.read() };
        let Some(rows) = ArrayHandle::from_value(rows) else {
            let status = unsafe {
                hash_invalid_pair_type(env, rows, 0, native_exception, &mut payload)
            };
            return read_outcome(status, payload);
        };
        let mut index = 0;
        while let Some(pair) = rows.get(index) {
            let Some(pair_array) = ArrayHandle::from_value(pair) else {
                let status = unsafe {
                    hash_invalid_pair_type(env, pair, index, native_exception, &mut payload)
                };
                return read_outcome(status, payload);
            };
            let count = pair_array.len();
            if count == 0 || count > 2 {
                let status = unsafe {
                    hash_invalid_pair_size(env, count, native_exception, &mut payload)
                };
                return read_outcome(status, payload);
            }
            let key = pair_array.get(0).unwrap_or(Value::NIL);
            let value = pair_array.get(1).unwrap_or(Value::NIL);
            let status = unsafe {
                nat_rust_hash_store_pair(
                    env, destination, key, value, native_exception, &mut payload,
                )
            };
            read_outcome(status, payload)?;
            index = index.wrapping_add(1);
        }
        Ok(0)
    })();
    unsafe { write_outcome(result, payload) }
}

// The handle and its owning Hash must stay live throughout the callbacks.
unsafe fn iterate(
    handle: &HashIterationHandle,
    visit: impl FnMut(Value, Value) -> RubyResult<()>,
) -> RubyResult<u64> {
    let _iteration = unsafe { HashIteration::enter(handle.depth) };
    unsafe { visit_entries(handle, visit) }
}

// The owner and cursor must stay live if the visitor calls back into Ruby.
unsafe fn visit_entries(
    handle: &HashIterationHandle,
    mut visit: impl FnMut(Value, Value) -> RubyResult<()>,
) -> RubyResult<u64> {
    unsafe {
        walk_entries(handle, |entry| {
            visit((*entry).key, (*entry).value)?;
            Ok(false)
        })
    }?;
    Ok(0)
}

// Keep the current cell start in a stack slot across the callback. A
// callback can unlink it, and the collector cannot trace interior pointers.
unsafe fn walk_entries(
    handle: &HashIterationHandle,
    mut matches: impl FnMut(*const HashKeyData) -> RubyResult<bool>,
) -> RubyResult<bool> {
    let mut node = unsafe { handle.head.read() };
    while !node.is_null() {
        let current = unsafe { nat_rust_hash_live_entry(&node) };
        let data = unsafe { key_data(current, handle.data_offset) };
        if matches(data)? {
            return Ok(true);
        }
        let previous = unsafe { nat_rust_hash_live_entry(&node) };
        let head = unsafe { handle.head.read() };
        node = unsafe { nat_rust_hash_next_key(head, previous, handle.data_offset) };
    }
    Ok(false)
}

// The entry stays live for the predicate and until the cursor advances.
unsafe fn any_entry(
    handle: &HashIterationHandle,
    matches: impl FnMut(*const HashKeyData) -> RubyResult<bool>,
) -> RubyResult<bool> {
    let _iteration = unsafe { HashIteration::enter(handle.depth) };
    unsafe { walk_entries(handle, matches) }
}

/// # Safety
///
/// The Hash and environment must stay live across Ruby callbacks. The
/// recursion slot belongs to the current fiber. Both outcome slots must
/// be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_inspect(
    env: *mut c_void,
    handle: &HashIterationHandle,
    slot: *mut *const RecursionFrame,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe {
        with_inspection(slot, handle.owner, |recursive| {
            let mut payload = 0;
            let prefix = if recursive { c"{...}" } else { c"{" };
            let status = nat_rust_string_create(prefix.as_ptr(), false, native_exception, &mut payload);
            let output = read_value_outcome(status, payload)?;
            if recursive {
                return Ok(output);
            }

            let mut first = true;
            let _iteration = HashIteration::enter(handle.depth);
            walk_entries(handle, |entry| {
                let mut label = false;
                let key = render_inspection(env, (*entry).key, true, &mut label, native_exception)?;
                let prefix = if first { core::ptr::null() } else { c", ".as_ptr() };
                let separator = if label { c": " } else { c" => " };
                let status = nat_rust_string_append_parts(
                    output, prefix, key, separator.as_ptr(), native_exception, &mut payload,
                );
                read_outcome(status, payload)?;
                first = false;

                let value = render_inspection(env, (*entry).value, false, &mut label, native_exception)?;
                let status = nat_rust_string_append_parts(
                    output, core::ptr::null(), value, core::ptr::null(), native_exception, &mut payload,
                );
                read_outcome(status, payload)?;
                Ok(false)
            })?;
            let status = nat_rust_string_append_parts(
                output, c"}".as_ptr(), Value::NIL, core::ptr::null(), native_exception, &mut payload,
            );
            read_outcome(status, payload)?;
            Ok(output)
        })
    };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The Hash, needle, and environment must stay live across comparisons.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_has_value(
    env: *mut c_void,
    handle: &HashIterationHandle,
    needle: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe {
        any_entry(handle, |entry| {
            elements_equal(env, native_exception, (*entry).value, needle, Comparison::Equal)
        })
    };
    unsafe { write_outcome(result.map(u64::from), payload) }
}

/// # Safety
///
/// Both hashes and the environment must stay live across comparisons.
/// The supplied sizes must describe the hashes on entry.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_is_subset(
    env: *mut c_void,
    subset: &HashIterationHandle,
    superset: *mut c_void,
    subset_size: usize,
    superset_size: usize,
    strict: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = if subset_size > superset_size || (strict && subset_size == superset_size) {
        Ok(false)
    } else {
        unsafe {
            any_entry(subset, |entry| {
                let Some(other) = lookup(env, superset, (*entry).key, native_exception)? else {
                    return Ok(true);
                };
                elements_equal(env, native_exception, (*entry).value, other, Comparison::Equal)
                    .map(|equal| !equal)
            })
        }
        .map(|mismatch| !mismatch)
    };
    unsafe { write_outcome(result.map(u64::from), payload) }
}

/// # Safety
///
/// The handle, environment, and initially empty destination Array must
/// stay live. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_collect_entries(
    env: *mut c_void,
    handle: &HashIterationHandle,
    destination: *mut c_void,
    keys: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let block = unsafe { Block::new(env, core::ptr::null_mut(), native_exception) };
    let mut index = 0;
    let result = unsafe {
        visit_entries(handle, |key, value| {
            store_value(destination, &block, index, if keys { key } else { value })?;
            index = index.wrapping_add(1);
            Ok(())
        })
    };
    unsafe { write_outcome(result, payload) }
}

/// # Safety
///
/// Both hashes, the environment, and the argument frame must stay live
/// across callbacks. The frame has count elements. Both outcome slots
/// must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_select_keys(
    env: *mut c_void,
    source: &HashIterationHandle,
    destination: *mut c_void,
    args: *const c_void,
    count: usize,
    except: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut payload_value = 0;
    let mut store = |key, value| {
        let status = unsafe {
            nat_rust_hash_store_pair(env, destination, key, value, native_exception, &mut payload_value)
        };
        read_outcome(status, payload_value).map(|_| ())
    };
    let result = (|| {
        if except {
            unsafe { visit_entries(source, &mut store) }?;
        }
        let mut index = 0;
        while index < count {
            let key = unsafe { nat_rust_argument_value(args, index) };
            if except {
                let mut payload = 0;
                let status = unsafe {
                    nat_rust_hash_delete_key(env, destination, key, native_exception, &mut payload)
                };
                read_outcome(status, payload)?;
            } else if let Some(value) = unsafe { lookup(env, source.owner, key, native_exception) }? {
                store(key, value)?;
            }
            index = index.wrapping_add(1);
        }
        Ok(0)
    })();
    unsafe { write_outcome(result, payload) }
}

/// # Safety
///
/// Both hashes and the environment must stay live. The recursion slot must
/// belong to the current fiber. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_compare_equal(
    env: *mut c_void,
    left: &HashIterationHandle,
    right: *mut c_void,
    slot: *mut *const RecursionFrame,
    strict: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
    let result = unsafe {
        with_comparison(slot, left.owner, right, comparison, |recursive| {
            if recursive {
                return Ok(true);
            }
            any_entry(left, |entry| {
                let Some(peer) = lookup(env, right, (*entry).key, native_exception)? else {
                    return Ok(true);
                };
                elements_equal(env, native_exception, (*entry).value, peer, comparison)
                    .map(|equal| !equal)
            })
            .map(|mismatch| !mismatch)
        })
    };
    unsafe { write_outcome(result.map(u64::from), payload) }
}

/// # Safety
///
/// The Hash and environment must stay live across Ruby calls. The
/// recursion slot belongs to the current fiber. Both outcome slots must
/// be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_digest(
    env: *mut c_void,
    handle: &HashIterationHandle,
    slot: *mut *const RecursionFrame,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe {
        with_hashing(slot, handle.owner, |recursive| {
            if recursive {
                return Ok(Value::NIL);
            }
            let component = |item| {
                if send_with_arguments(env, Value::from_bits(handle.owner as u64), c"eql?", &[item], native_exception)?.is_truthy() {
                    return Ok(None);
                }
                let value = value_hash(env, item, native_exception)?;
                if value.is_nil() {
                    return Ok(None);
                }
                hash_as_i64(env, value, native_exception).map(Some)
            };
            let mut digest = 10889;
            walk_entries(handle, |entry| {
                let value = component((*entry).value)?;
                let key = component((*entry).key)?;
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
            box_hash(digest, native_exception)
        })
    };
    unsafe { write_value_outcome(result, payload) }
}

// Keep the discriminants in sync with HashTraversal in the C++ bridge.
#[repr(u8)]
#[allow(dead_code)] // The native bindings supply the variants.
pub(crate) enum HashTraversal {
    Each,
    DeleteIf,
    KeepIf,
}

/// # Safety
///
/// The handle, its owning Hash, the environment, and the block when present
/// must stay live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_iterate(
    env: *mut c_void,
    block: *mut c_void,
    handle: &HashIterationHandle,
    traversal: HashTraversal,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let (name, pair_as_array, delete_truthy) = match traversal {
        HashTraversal::Each => (c"each", true, false),
        HashTraversal::DeleteIf => (c"delete_if", false, true),
        HashTraversal::KeepIf => (c"keep_if", false, false),
    };
    if block.is_null() {
        let owner = Value::from_bits(handle.owner as u64);
        let outcome = crate::block::sized_enumerator(env, owner, name, &[], Some(hash_size_block), Value::NIL, native_exception);
        return unsafe { write_value_outcome(outcome, payload) };
    }

    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = (|| {
        let mut scratch = 0;
        if !pair_as_array {
            unsafe { assert_mutable(env, handle.owner, native_exception) }?;
        }
        if !unsafe { handle.head.read() }.is_null() {
            unsafe {
                iterate(handle, |key, value| {
                    if pair_as_array {
                        let pair = array_pair(key, value, native_exception)?;
                        block.run(&[pair])?;
                    } else if block.run(&[key, value])?.is_truthy() == delete_truthy {
                        let status = nat_rust_hash_delete_key(
                            env, handle.owner, key, native_exception, &mut scratch,
                        );
                        read_outcome(status, scratch)?;
                    }
                    Ok(())
                })?;
            }
        }
        Ok(Value::from_bits(handle.owner as u64))
    })();
    unsafe { write_value_outcome(result, payload) }
}

unsafe fn assert_mutable(
    env: *mut c_void,
    hash: *mut c_void,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut payload = 0;
    let status = unsafe { nat_rust_hash_assert_mutable(env, hash, native_exception, &mut payload) };
    read_outcome(status, payload).map(|_| ())
}

/// # Safety
///
/// The source, environment and any non-null block must stay live across
/// callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_to_h(
    env: *mut c_void,
    block: *mut c_void,
    source: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    if block.is_null() {
        return unsafe { write_value_outcome(to_h_without_block(env, source, native_exception), payload) };
    }

    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = (|| {
        let mut handle = core::mem::MaybeUninit::<HashIterationHandle>::uninit();
        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_prepare_to_h(source, handle.as_mut_ptr(), native_exception, &mut payload)
        };
        let result = read_value_outcome(status, payload)?;
        let destination = result.to_bits() as *mut c_void;
        let handle = unsafe { handle.assume_init_ref() };
        unsafe {
            iterate(handle, |key, value| {
                let pair = block.run(&[key, value])?;
                let mut key = Value::NIL;
                let mut value = Value::NIL;
                let status = nat_rust_hash_coerce_pair(
                    env, pair, &mut key, &mut value, native_exception, &mut payload,
                );
                read_outcome(status, payload)?;
                let status = nat_rust_hash_store_pair(
                    env, destination, key, value, native_exception, &mut payload,
                );
                read_outcome(status, payload).map(|_| ())
            })?;
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The receiver, environment, any non-null block, and the argument
/// frame must stay live across Ruby calls. The frame has count elements.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_merge(
    env: *mut c_void,
    block: *mut c_void,
    receiver: *mut c_void,
    in_place: bool,
    args: *const c_void,
    count: usize,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = (|| {
        let mut payload = 0;
        let result = if in_place {
            Value::from_bits(receiver as u64)
        } else {
            let status = unsafe {
                nat_rust_hash_duplicate(env, receiver, native_exception, &mut payload)
            };
            read_value_outcome(status, payload)?
        };
        let destination = result.to_bits() as *mut c_void;
        unsafe { assert_mutable(env, destination, native_exception) }?;

        let mut index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let mut source = core::mem::MaybeUninit::<HashIterationHandle>::uninit();
            let status = unsafe {
                nat_rust_hash_merge_source(
                    env, argument, source.as_mut_ptr(), native_exception, &mut payload,
                )
            };
            read_outcome(status, payload)?;
            // Keep the bridge-written owner pointer alongside the cursor.
            let source = unsafe { source.assume_init_ref() };
            unsafe {
                iterate(source, |key, incoming| {
                    let value = if block.block.is_null() {
                        incoming
                    } else if let Some(previous) = lookup(env, destination, key, native_exception)? {
                        block.run(&[key, previous, incoming])?
                    } else {
                        incoming
                    };
                    let status = nat_rust_hash_store_pair(
                        env, destination, key, value, native_exception, &mut payload,
                    );
                    read_outcome(status, payload).map(|_| ())
                })
            }?;
            index = index.wrapping_add(1);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(result, payload) }
}

// These entry points require initialized storage except when writing the
// whole payload with set_default or copy_default.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_set_default(defaults: *mut HashDefault, value: Value) {
    unsafe { defaults.write(HashDefault { value, proc: Value::NIL }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_copy_default(
    destination: *mut HashDefault,
    source: *const HashDefault,
) {
    unsafe { destination.write(source.read()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_set_default_proc(
    defaults: *mut HashDefault,
    proc: Value,
) {
    unsafe { (*defaults).proc = proc };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_default_proc(defaults: *const HashDefault) -> Value {
    unsafe { (*defaults).proc }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_default_value(defaults: *const HashDefault) -> Value {
    unsafe { (*defaults).value }
}

/// # Safety
///
/// The payload, visitor, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_trace_default(
    defaults: *const HashDefault,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let defaults = unsafe { defaults.read() };
    let visit = |value: Value| {
        if value.is_nil() {
            return Ok(0);
        }
        let mut payload = 0;
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, &mut payload) };
        read_outcome(status, payload)
    };
    let result = visit(defaults.value).and_then(|_| visit(defaults.proc));
    unsafe { write_outcome(result, payload) }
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
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    if key.to_bits() == entry_key.to_bits() {
        return Ok(true);
    }
    let mut payload = 0;
    let status = unsafe {
        nat_rust_hash_key_eql(env, key, entry_key, native_exception, &mut payload)
    };
    read_outcome(status, payload).map(|value| value != 0)
}

// The table and query remain live across Ruby callbacks. The offset is
// shared by all entries in the table, including entries added by a callback.
unsafe fn probe(
    table: *const HashTable,
    env: *mut c_void,
    key: Value,
    hash: usize,
    offset: usize,
    native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    'restart: loop {
        if unsafe { (*table).len } == 0 {
            break;
        }
        let mut revision = unsafe { (*table).revision };
        let mut node = unsafe { (*table).bucket(hash).read() };
        while !node.is_null() {
            let links = unsafe { key_data(node, offset) };
            if unsafe { (*links).hash } == hash {
                let entry_key = unsafe { (*links).key };
                let matches = unsafe { keys_match(env, key, entry_key, native_exception) }?;
                // Reacquire the bucket after changes made by Ruby.
                let current = unsafe { (*table).revision };
                if current != revision {
                    if unsafe { (*table).len } == 0 {
                        break 'restart;
                    }
                    let mut live = unsafe { (*table).bucket(hash).read() };
                    while !live.is_null() && live != node {
                        live = unsafe { (*key_data(live, offset)).bucket_next };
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

// A Hash is an object header followed by this data. Rust lays the object
// out itself; hash_object.hpp mirrors it for the C++ handle class.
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

const HASH_DATA_OFFSET: usize = 48;
const HASH_SIZE: usize = HASH_DATA_OFFSET + core::mem::size_of::<HashData>();
const _: () = assert!(core::mem::size_of::<HashData>() == 80);

fn hash_data(hash: *const c_void) -> *mut HashData {
    hash.cast::<u8>().wrapping_add(HASH_DATA_OFFSET).cast_mut().cast()
}

/// The data of a Hash, for the C++ handle class.
#[no_mangle]
extern "C" fn nat_rust_hash_data(hash: *const c_void) -> *mut HashData {
    hash_data(hash)
}

/// An empty Hash of class `klass`.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_hash(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::HASH, HASH_SIZE, native_exception).map(|cell| {
        let data = hash_data(cell.cast());
        unsafe {
            (*data).key_list = core::ptr::null_mut();
            nat_rust_hash_table_init(&raw mut (*data).table);
            (*data).iteration_depth = 0;
            (*data).is_ruby2_keywords_hash = false;
            nat_rust_hash_set_default(&raw mut (*data).defaults, Value::NIL);
        }
        Value::from_bits(cell as u64)
    });
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_hash_table_drop(&raw mut (*hash_data(object)).table) };
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = hash_data(object);
    let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits((*data).key_list as u64), native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_hash_trace_default(&raw const (*data).defaults, visitor, native_exception, payload) }
}

#[repr(C)]
pub(crate) struct HashTableHandle {
    owner: *mut c_void,
    table: *mut HashTable,
    head: *mut *mut c_void,
    iteration_depth: *const usize,
}

// Reads the cursor through memory so the conservative stack scan keeps
// seeing the entry while Ruby callbacks run.
unsafe fn nat_rust_hash_live_entry(cursor: *const *mut c_void) -> *mut c_void {
    core::hint::black_box(unsafe { *cursor })
}

unsafe fn nat_rust_hash_key_eql(env: *mut c_void, key: Value, entry_key: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, key, c"eql?", &[entry_key], ne).map(|result| u64::from(result.is_truthy()));
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_hash_key_is_numeric(key: Value) -> bool {
    let kind = unsafe { crate::object::nat_rust_value_type(key) };
    kind == crate::object::FLOAT || kind == crate::object::INTEGER
}

unsafe fn nat_rust_hash_call_key_hash(env: *mut c_void, key: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, key, c"hash", &[], ne).and_then(|hash| {
        let hash = crate::value::coerce_value(env, hash, crate::value::ValueConversion::Integer, ne)?;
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
    });
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_hash_insert_error(env: *mut c_void, out_of_memory: bool, ne: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome: RubyResult<u64> = if out_of_memory {
        raise(env, c"NoMemoryError", &[Part::Text(b"failed to allocate memory")], ne)
    } else {
        raise(env, c"RuntimeError", &[Part::Text(b"can't add a new key into hash during iteration")], ne)
    };
    unsafe { write_outcome(outcome, payload) }
}

impl HashTableHandle {
    unsafe fn key_hash(
        &self,
        env: *mut c_void,
        key: Value,
        native_exception: *mut c_void,
    ) -> RubyResult<usize> {
        if unsafe { (*self.table).compare_by_identity } && !unsafe { nat_rust_hash_key_is_numeric(key) } {
            // Mix the tagged identity word. It is the cell address for heap
            // objects and the identity itself for nil, true, and false.
            return Ok(identity_hash(key.to_bits()));
        }
        let mut payload = 0;
        let status = unsafe {
            nat_rust_hash_call_key_hash(env, key, native_exception, &mut payload)
        };
        read_outcome(status, payload).map(|hash| hash as usize)
    }

    unsafe fn data_offset(&self) -> usize {
        let head = unsafe { self.head.read() };
        if head.is_null() {
            return 0;
        }
        HASH_KEY_DATA_OFFSET
    }

    // The caller holds the collector lock and has ruled out an existing key.
    unsafe fn insert_new(
        &self,
        env: *mut c_void,
        key: Value,
        value: Value,
        hash: usize,
        native_exception: *mut c_void,
    ) -> RubyResult<()> {
        let mut payload = 0;
        let entry = unsafe { allocate_entry(key, value, hash) };
        let offset = HASH_KEY_DATA_OFFSET;
        if entry.is_null() {
            let status = unsafe { nat_rust_hash_insert_error(env, true, native_exception, &mut payload) };
            return read_outcome(status, payload).map(|_| ());
        }
        // Publish the bucket and insertion order together, without callbacks.
        if !unsafe { table_insert(self.table, entry, offset) } {
            let status = unsafe {
                nat_rust_hash_insert_error(env, true, native_exception, &mut payload)
            };
            return read_outcome(status, payload).map(|_| ());
        }
        unsafe { link_key(self.head, entry, offset) };
        Ok(())
    }

    // The entry must still belong to this table under the collector lock.
    unsafe fn remove_entry(&self, entry: *mut c_void, offset: usize) {
        unsafe {
            table_remove(self.table, entry, offset);
            unlink_key(self.head, entry, offset);
        }
    }
}

/// # Safety
///
/// The handle and all its fields must remain valid while the caller holds
/// the recursive collector lock. Both outcome slots and found must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_lookup(
    env: *mut c_void,
    handle: &HashTableHandle,
    key: Value,
    remove: bool,
    found: *mut bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        let hash = unsafe { handle.key_hash(env, key, native_exception) }?;
        let offset = unsafe { handle.data_offset() };
        let entry = unsafe { probe(handle.table, env, key, hash, offset, native_exception) }?;
        unsafe { found.write(!entry.is_null()) };
        if entry.is_null() {
            return Ok(Value::NIL);
        }
        let value = unsafe { (*key_data(entry, offset)).value };
        if remove {
            unsafe { handle.remove_entry(entry, offset) };
        }
        Ok(value)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The handle and all its fields must remain valid while the caller holds
/// the recursive collector lock. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_table_put(
    env: *mut c_void,
    handle: &HashTableHandle,
    key: Value,
    value: Value,
    only_if_absent: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        let hash = unsafe { handle.key_hash(env, key, native_exception) }?;
        let offset = unsafe { handle.data_offset() };
        let entry = unsafe { probe(handle.table, env, key, hash, offset, native_exception) }?;
        if !entry.is_null() {
            if !only_if_absent {
                unsafe { (*key_data(entry, offset)).value = value };
            }
            return Ok(0);
        }
        let mut payload = 0;
        if unsafe { handle.iteration_depth.read() } != 0 {
            let status = unsafe {
                nat_rust_hash_insert_error(env, false, native_exception, &mut payload)
            };
            return read_outcome(status, payload);
        }

        unsafe { handle.insert_new(env, key, value, hash, native_exception) }?;
        Ok(1)
    })();
    unsafe { write_outcome(result, payload) }
}

/// # Safety
///
/// The caller holds the collector lock. Both handles and both outcome
/// slots must be valid. The destination is empty and has the source's
/// comparison mode.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_copy_entries(
    env: *mut c_void,
    source: &HashIterationHandle,
    destination: &HashTableHandle,
    omit_nil: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = unsafe {
        walk_entries(source, |entry| {
            let value = (*entry).value;
            if !omit_nil || !value.is_nil() {
                destination.insert_new(
                    env, (*entry).key, value, (*entry).hash, native_exception,
                )?;
            }
            Ok(false)
        })
    };
    unsafe { write_outcome(result.map(u64::from), payload) }
}

/// # Safety
///
/// The caller holds the recursive collector lock. All handles and output
/// slots stay live. The scratch table belongs to this call and starts empty.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_rebuild(
    env: *mut c_void,
    source: &HashIterationHandle,
    receiver: &HashTableHandle,
    scratch: &HashTableHandle,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        unsafe {
            iterate(source, |key, value| {
                let mut payload = 0;
                let status = nat_rust_hash_store_pair(
                    env, scratch.owner, key, value, native_exception, &mut payload,
                );
                read_outcome(status, payload).map(|_| ())
            })
        }?;

        // Install the rebuilt table only after all Ruby calls succeed.
        unsafe {
            let old_head = receiver.head.read();
            if !old_head.is_null() {
                nat_rust_hash_clear_links(old_head, receiver.data_offset());
            }
            move_table(receiver.table, scratch.table);
            receiver.head.write(scratch.head.read());
            scratch.head.write(core::ptr::null_mut());
        }
        Ok(0)
    })();
    unsafe { write_outcome(result, payload) }
}

/// # Safety
///
/// The caller holds the collector lock and the handle must remain live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_compact_in_place(handle: &HashTableHandle) -> bool {
    let offset = unsafe { handle.data_offset() };
    let mut node = unsafe { handle.head.read() };
    let mut changed = false;
    while !node.is_null() {
        // Resolve the successor while this entry still belongs to the list.
        let next = unsafe { nat_rust_hash_next_key(handle.head.read(), node, offset) };
        if unsafe { (*key_data(node, offset)).value }.is_nil() {
            unsafe { handle.remove_entry(node, offset) };
            changed = true;
        }
        node = next;
    }
    changed
}

// The hash and environment must remain live throughout the lookup.
pub(crate) unsafe fn lookup(
    env: *mut c_void,
    hash: *mut c_void,
    key: Value,
    native_exception: *mut c_void,
) -> RubyResult<Option<Value>> {
    let mut found = false;
    let mut payload = 0;
    let status = unsafe {
        nat_rust_hash_lookup(env, hash, key, &mut found, native_exception, &mut payload)
    };
    let value = read_value_outcome(status, payload)?;
    Ok(found.then_some(value))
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

    if let Some(value) = unsafe { lookup(block.env, hash, key, block.native_exception) }? {
        return Ok(value);
    }
    if has_block {
        return block.run(&[key]);
    }
    if let Some(value) = default_value {
        return Ok(value);
    }

    key_error(block.env, hash, key, block.native_exception)
}

/// # Safety
///
/// The environment, hash, and key must stay live across Ruby calls. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_ref(
    env: *mut c_void,
    hash: *mut c_void,
    key: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = (|| {
        if let Some(value) = unsafe { lookup(env, hash, key, native_exception) }? {
            return Ok(value);
        }

        send_with_arguments(env, Value::from_bits(hash as u64), c"default", &[key], native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The environment, hash, and initialized default payload must stay live.
/// The key pointer must be null or point to a live tagged value. Both
/// outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_get_default(
    env: *mut c_void,
    hash: *mut c_void,
    defaults: *const HashDefault,
    key: *const Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let defaults = unsafe { defaults.read() };
    let result = if defaults.proc.is_nil() {
        Ok(defaults.value)
    } else if let Some(&key) = unsafe { key.as_ref() } {
        crate::proc_object::call_proc_values(env, defaults.proc, &[Value::from_bits(hash as u64), key], native_exception)
    } else {
        Ok(Value::NIL)
    };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// All handles must stay live. The default pointer must be null or point to
/// a live tagged value. The native exception and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_fetch(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    hash: *mut c_void,
    key: Value,
    default_value: *const Value,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let default_value = unsafe { default_value.as_ref() }.copied();
    let result = unsafe { fetch(hash, &mut block, key, default_value) };
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// All handles must stay live, and the argument frame must have at least
/// count elements. The native exception and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_hash_fetch_values(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    hash: *mut c_void,
    args: *const c_void,
    count: usize,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let result = unsafe {
        fetch_values(args, count, &mut block, |block, key| {
            fetch(hash, block, key, None)
        })
    };
    unsafe { write_value_outcome(result, payload) }
}

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

fn iteration_handle(hash: Value) -> HashIterationHandle {
    let owner = hash.to_bits() as *mut c_void;
    let data = hash_data(owner);
    let head = unsafe { (*data).key_list };
    let data_offset = if head.is_null() { 0 } else { HASH_KEY_DATA_OFFSET };
    unsafe { HashIterationHandle { owner, head: &raw const (*data).key_list, depth: &raw mut (*data).iteration_depth, data_offset } }
}

fn hash_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn traverse_method(env: *mut c_void, hash: Value, block: *mut c_void, traversal: HashTraversal, ne: *mut c_void) -> RubyResult<Value> {
    let handle = iteration_handle(hash);
    hash_outcome(|p| unsafe { nat_rust_hash_iterate(env, block, &handle, traversal, ne, p) })
}

fn recursion_slot() -> *mut *const RecursionFrame {
    unsafe { nat_rust_fiber_recursion_slot() }.cast()
}

crate::rust_method::rust_method!(nat_rust_hash_each, |env, h, _, _, b, ne| traverse_method(env, h, b, HashTraversal::Each, ne));
crate::rust_method::rust_method!(nat_rust_hash_delete_if, |env, h, _, _, b, ne| traverse_method(env, h, b, HashTraversal::DeleteIf, ne));
crate::rust_method::rust_method!(nat_rust_hash_keep_if, |env, h, _, _, b, ne| traverse_method(env, h, b, HashTraversal::KeepIf, ne));
crate::rust_method::rust_method!(nat_rust_hash_hash, |env, h, _, _, _, ne| {
    let handle = iteration_handle(h);
    hash_outcome(|p| unsafe { nat_rust_hash_digest(env, &handle, recursion_slot(), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_hash_value_p, |env, h, args, _, _, ne| {
    let handle = iteration_handle(h);
    let found = hash_outcome(|p| unsafe { nat_rust_hash_has_value(env, &handle, args.get(0), ne, p) })?;
    Ok(Value::from_bool(found.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_hash_inspect_method, |env, h, _, _, _, ne| {
    let handle = iteration_handle(h);
    hash_outcome(|p| unsafe { nat_rust_hash_inspect(env, &handle, recursion_slot(), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_hash_fetch_values_method, |env, h, args, _, b, ne| {
    hash_outcome(|p| unsafe { nat_rust_hash_fetch_values(env, b, ne, h.to_bits() as *mut c_void, args.frame(), args.len(), p) })
});
crate::rust_method::rust_method!(nat_rust_hash_merge_method, |env, h, args, _, b, ne| {
    hash_outcome(|p| unsafe { nat_rust_hash_merge(env, b, h.to_bits() as *mut c_void, false, args.frame(), args.len(), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_hash_update, |env, h, args, _, b, ne| {
    hash_outcome(|p| unsafe { nat_rust_hash_merge(env, b, h.to_bits() as *mut c_void, true, args.frame(), args.len(), ne, p) })
});

unsafe fn nat_rust_hash_table_of(hash: Value) -> *const c_void {
    unsafe { (&raw const (*hash_data(hash.to_bits() as *const c_void)).table).cast() }
}

unsafe fn nat_rust_hash_defaults_of(hash: Value) -> *const c_void {
    unsafe { (&raw const (*hash_data(hash.to_bits() as *const c_void)).defaults).cast() }
}

unsafe fn nat_rust_hash_ruby2_keywords_flag(hash: Value) -> *mut bool {
    unsafe { &raw mut (*hash_data(hash.to_bits() as *const c_void)).is_ruby2_keywords_hash }
}

unsafe fn nat_rust_hash_set_identity(hash: Value, compare_by_identity: bool) {
    unsafe { nat_rust_hash_table_set_identity(nat_rust_hash_table_of(hash).cast_mut().cast(), compare_by_identity) };
}

// An empty Hash of `class`, comparing keys by identity when asked.
unsafe fn nat_rust_hash_new_of_class(class: Value, compare_by_identity: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let status = unsafe { nat_rust_construct_hash(class, native_exception, payload) };
    if matches!(status, Status::Ok) {
        unsafe { nat_rust_hash_set_identity(Value::from_bits(*payload), compare_by_identity) };
    }
    status
}

unsafe fn nat_rust_hash_new_with_identity(compare_by_identity: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let class = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash) };
    unsafe { nat_rust_hash_new_of_class(Value::from_bits(class as u64), compare_by_identity, native_exception, payload) }
}

unsafe fn nat_rust_hash_new_like(hash: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_hash_new_with_identity(compares_by_identity(hash), native_exception, payload) }
}

pub(crate) fn hash_len(hash: Value) -> usize {
    unsafe { nat_rust_hash_table_len(nat_rust_hash_table_of(hash).cast()) }
}

fn hash_pointer(hash: Value) -> *mut c_void {
    hash.to_bits() as *mut c_void
}

fn subset_method(env: *mut c_void, hash: Value, other: Value, reverse: bool, strict: bool, ne: *mut c_void) -> RubyResult<Value> {
    let operand = crate::value::coerce_value(env, other, crate::value::ValueConversion::Hash, ne)?;
    let (subset, superset) = if reverse { (operand, hash) } else { (hash, operand) };
    let handle = iteration_handle(subset);
    let mut detail = 0;
    let status = unsafe { nat_rust_hash_is_subset(env, &handle, hash_pointer(superset), hash_len(subset), hash_len(superset), strict, ne, &mut detail) };
    Ok(Value::from_bool(crate::read_outcome(status, detail)? != 0))
}

fn equal_method(env: *mut c_void, hash: Value, other: Value, strict: bool, ne: *mut c_void) -> RubyResult<Value> {
    let other_type = unsafe { crate::object::nat_rust_value_type(other) };
    if other_type != crate::object::HASH || hash_len(hash) != hash_len(other) {
        return Ok(Value::from_bool(false));
    }
    let handle = iteration_handle(hash);
    let mut detail = 0;
    let status = unsafe { nat_rust_hash_compare_equal(env, &handle, hash_pointer(other), recursion_slot(), strict, ne, &mut detail) };
    Ok(Value::from_bool(crate::read_outcome(status, detail)? != 0))
}

fn select_method(env: *mut c_void, hash: Value, args: &crate::rust_method::MethodArgs, except: bool, ne: *mut c_void) -> RubyResult<Value> {
    let result = hash_outcome(|p| unsafe { nat_rust_hash_new_like(hash, ne, p) })?;
    let handle = iteration_handle(hash);
    let mut detail = 0;
    let status = unsafe { nat_rust_hash_select_keys(env, &handle, hash_pointer(result), args.frame(), args.len(), except, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(result)
}

pub(crate) fn entries_method(env: *mut c_void, hash: Value, keys: bool, ne: *mut c_void) -> RubyResult<Value> {
    let (_, result) = crate::array_object::ArrayHandle::create(hash_len(hash), ne)?;
    let handle = iteration_handle(hash);
    let mut detail = 0;
    let status = unsafe { nat_rust_hash_collect_entries(env, &handle, result.to_bits() as *mut c_void, keys, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_hash_lt, |env, h, args, _, _, ne| subset_method(env, h, args.get(0), false, true, ne));
crate::rust_method::rust_method!(nat_rust_hash_lte, |env, h, args, _, _, ne| subset_method(env, h, args.get(0), false, false, ne));
crate::rust_method::rust_method!(nat_rust_hash_gt, |env, h, args, _, _, ne| subset_method(env, h, args.get(0), true, true, ne));
crate::rust_method::rust_method!(nat_rust_hash_gte, |env, h, args, _, _, ne| subset_method(env, h, args.get(0), true, false, ne));
crate::rust_method::rust_method!(nat_rust_hash_eq, |env, h, args, _, _, ne| equal_method(env, h, args.get(0), false, ne));
crate::rust_method::rust_method!(nat_rust_hash_eql, |env, h, args, _, _, ne| equal_method(env, h, args.get(0), true, ne));
crate::rust_method::rust_method!(nat_rust_hash_except, |env, h, args, _, _, ne| select_method(env, h, &args, true, ne));
crate::rust_method::rust_method!(nat_rust_hash_slice, |env, h, args, _, _, ne| select_method(env, h, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_hash_keys, |env, h, _, _, _, ne| entries_method(env, h, true, ne));
crate::rust_method::rust_method!(nat_rust_hash_values, |env, h, _, _, _, ne| entries_method(env, h, false, ne));
crate::rust_method::rust_method!(nat_rust_hash_fetch_method, |env, h, args, _, b, ne| {
    let fallback = if args.len() > 1 { Some(args.get(1)) } else { None };
    let fallback_pointer = fallback.as_ref().map_or(core::ptr::null(), |value| value as *const Value);
    hash_outcome(|p| unsafe { nat_rust_hash_fetch(env, b, ne, hash_pointer(h), args.get(0), fallback_pointer, p) })
});
crate::rust_method::rust_method!(nat_rust_hash_default, |env, h, args, _, _, ne| {
    let key = if args.len() > 0 { Some(args.get(0)) } else { None };
    let key_pointer = key.as_ref().map_or(core::ptr::null(), |value| value as *const Value);
    hash_outcome(|p| unsafe { nat_rust_hash_get_default(env, hash_pointer(h), nat_rust_hash_defaults_of(h).cast(), key_pointer, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_hash_default_proc_method, |_, h, _, _, _, _| Ok(unsafe { nat_rust_hash_default_proc(nat_rust_hash_defaults_of(h).cast()) }));
crate::rust_method::rust_method!(nat_rust_hash_to_h_method, |env, h, _, _, b, ne| hash_outcome(|p| unsafe { nat_rust_hash_to_h(env, b, hash_pointer(h), ne, p) }));
crate::rust_method::rust_method!(nat_rust_hash_ref_method, |env, h, args, _, _, ne| hash_outcome(|p| unsafe { nat_rust_hash_ref(env, hash_pointer(h), args.get(0), ne, p) }));
crate::rust_method::rust_method!(nat_rust_hash_size, |_, h, _, _, _, _| Ok(Value::from_fixnum(hash_len(h) as i64)));
crate::rust_method::rust_method!(nat_rust_hash_empty_p, |_, h, _, _, _, _| Ok(Value::from_bool(hash_len(h) == 0)));
crate::rust_method::rust_method!(nat_rust_hash_compare_by_identity_p, |_, h, _, _, _, _| {
    Ok(Value::from_bool(unsafe { nat_rust_hash_table_compares_by_identity(nat_rust_hash_table_of(h).cast()) }))
});
crate::rust_method::rust_method!(nat_rust_hash_to_hash, |_, h, _, _, _, _| Ok(h));


fn table_handle(hash: Value) -> HashTableHandle {
    let owner = hash.to_bits() as *mut c_void;
    let data = hash_data(owner);
    unsafe {
        HashTableHandle {
            owner,
            table: &raw mut (*data).table,
            head: &raw mut (*data).key_list,
            iteration_depth: &raw const (*data).iteration_depth,
        }
    }
}

/// Inserts `value` under `key` unless the key is already present, keeping
/// the key as given. Returns whether it inserted.
pub(crate) fn put_if_absent(env: *mut c_void, hash: Value, key: Value, value: Value, native_exception: *mut c_void) -> RubyResult<bool> {
    let handle = table_handle(hash);
    let _lock = crate::gc::GcLock::new();
    let mut payload = 0;
    let status = unsafe { nat_rust_hash_table_put(env, &handle, key, value, true, native_exception, &mut payload) };
    Ok(read_outcome(status, payload)? != 0)
}

/// The value stored under `key`, removing the entry when `remove` is set.
pub(crate) fn lookup_entry(env: *mut c_void, hash: Value, key: Value, remove: bool, native_exception: *mut c_void) -> RubyResult<Option<Value>> {
    let handle = table_handle(hash);
    let _lock = crate::gc::GcLock::new();
    let mut found = false;
    let mut payload = 0;
    let status = unsafe { nat_rust_hash_table_lookup(env, &handle, key, remove, &mut found, native_exception, &mut payload) };
    let value = read_value_outcome(status, payload)?;
    Ok(found.then_some(value))
}

/// Whether `key` is present, removing it when `remove` is set.
pub(crate) fn lookup_key(env: *mut c_void, hash: Value, key: Value, remove: bool, native_exception: *mut c_void) -> RubyResult<bool> {
    let handle = table_handle(hash);
    let _lock = crate::gc::GcLock::new();
    let mut found = false;
    let mut payload = 0;
    let status = unsafe { nat_rust_hash_table_lookup(env, &handle, key, remove, &mut found, native_exception, &mut payload) };
    read_value_outcome(status, payload)?;
    Ok(found)
}

/// A copy of a Hash for dup and clone: its entries, default, and identity
/// comparison.
///
/// # Safety
///
/// `source` is a live Hash and the outcome slots writable.
pub(crate) unsafe extern "C" fn copy_hash(env: *mut c_void, source: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let _lock = crate::gc::GcLock::new();
        let klass = Value::from_bits(unsafe { crate::object::nat_rust_value_class(source) } as u64);
        let copy = hash_outcome(|p| unsafe { nat_rust_construct_hash(klass, ne, p) })?;
        unsafe {
            crate::object::nat_rust_copy_object_header(copy.to_bits() as *mut c_void, source.to_bits() as *const c_void);
            nat_rust_hash_set_identity(copy, compares_by_identity(source));
            nat_rust_hash_copy_default(defaults_mut(copy), defaults_mut(source));
        }
        copy_entries(env, source, copy, false, ne)?;
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn compares_by_identity(hash: Value) -> bool {
    unsafe { nat_rust_hash_table_compares_by_identity(nat_rust_hash_table_of(hash).cast()) }
}

fn iterating(hash: Value) -> bool {
    let depth = unsafe { table_handle(hash).iteration_depth.read() };
    depth > 0
}

fn rebuild_hash(env: *mut c_void, hash: Value, compare_by_identity: bool, ne: *mut c_void) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let scratch = hash_outcome(|p| unsafe { nat_rust_hash_new_with_identity(compare_by_identity, ne, p) })?;
    let source = iteration_handle(hash);
    let receiver = table_handle(hash);
    let staged = table_handle(scratch);
    hash_outcome(|p| unsafe { nat_rust_hash_rebuild(env, &source, &receiver, &staged, ne, p) })?;
    Ok(hash)
}

crate::rust_method::rust_method!(nat_rust_hash_clear, |env, h, _, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    let _lock = crate::gc::GcLock::new();
    let handle = table_handle(h);
    unsafe {
        let head = handle.head.read();
        if !head.is_null() {
            nat_rust_hash_clear_links(head, handle.data_offset());
        }
        nat_rust_hash_table_clear(handle.table);
        handle.head.write(core::ptr::null_mut());
    }
    Ok(h)
});
crate::rust_method::rust_method!(nat_rust_hash_compact_bang, |env, h, _, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    let _lock = crate::gc::GcLock::new();
    let handle = table_handle(h);
    Ok(if unsafe { nat_rust_hash_compact_in_place(&handle) } { h } else { Value::NIL })
});
crate::rust_method::rust_method!(nat_rust_hash_compare_by_identity, |env, h, _, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    if compares_by_identity(h) {
        return Ok(h);
    }
    if iterating(h) {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"compare_by_identity during iteration", ne);
    }
    rebuild_hash(env, h, true, ne)
});
crate::rust_method::rust_method!(nat_rust_hash_rehash, |env, h, _, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    if iterating(h) {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"rehash during iteration", ne);
    }
    rebuild_hash(env, h, compares_by_identity(h), ne)
});
crate::rust_method::rust_method!(nat_rust_hash_set_default_method, |env, h, args, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    let value = args.get(0);
    unsafe { nat_rust_hash_set_default(nat_rust_hash_defaults_of(h).cast_mut().cast(), value) };
    Ok(value)
});

pub(crate) fn new_hash(ne: *mut c_void) -> RubyResult<Value> {
    hash_outcome(|p| unsafe { nat_rust_hash_new_with_identity(false, ne, p) })
}

fn table_lookup(env: *mut c_void, hash: Value, key: Value, remove: bool, ne: *mut c_void) -> RubyResult<Option<Value>> {
    let _lock = crate::gc::GcLock::new();
    let handle = table_handle(hash);
    let mut found = false;
    let value = hash_outcome(|p| unsafe { nat_rust_hash_table_lookup(env, &handle, key, remove, &mut found, ne, p) })?;
    Ok(if found { Some(value) } else { None })
}

crate::rust_method::rust_method!(nat_rust_hash_store, |env, h, args, _, _, ne| {
    let value = args.get(1);
    store_entry(env, h, args.get(0), value, ne)?;
    Ok(value)
});

// Hash#[]=: an unfrozen String key is stored as a frozen copy unless the
// hash compares by identity.
pub(crate) fn store_entry(env: *mut c_void, h: Value, mut key: Value, value: Value, ne: *mut c_void) -> RubyResult<()> {
    let _lock = crate::gc::GcLock::new();
    crate::assert_not_frozen(env, h, ne)?;
    let is_string = unsafe { crate::object::nat_rust_value_type(key) } == crate::object::STRING;
    if !compares_by_identity(h) && is_string && !unsafe { crate::object::nat_rust_value_is_frozen(key) } {
        key = unsafe { crate::object::duplicate_value(env, key, ne) }?;
        unsafe { crate::object::nat_rust_freeze_object_data(crate::object::object_header(key.to_bits() as *const c_void)) };
    }
    let handle = table_handle(h);
    hash_outcome(|p| unsafe { nat_rust_hash_table_put(env, &handle, key, value, false, ne, p) })?;
    Ok(())
}

unsafe fn nat_rust_hash_store_pair(env: *mut c_void, destination: *mut c_void, key: Value, value: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(store_entry(env, Value::from_bits(destination as u64), key, value, ne).map(|_| 0), payload) }
}

unsafe fn nat_rust_hash_delete_key(env: *mut c_void, hash: *mut c_void, key: Value, ne: *mut c_void, payload: *mut u64) -> Status {
    let hash = Value::from_bits(hash as u64);
    let outcome = crate::assert_not_frozen(env, hash, ne).and_then(|_| table_lookup(env, hash, key, true, ne)).map(|_| 0);
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_hash_assert_mutable(env: *mut c_void, hash: *mut c_void, ne: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(crate::assert_not_frozen(env, Value::from_bits(hash as u64), ne).map(|_| 0), payload) }
}

unsafe fn nat_rust_hash_lookup(env: *mut c_void, hash: *mut c_void, key: Value, found: *mut bool, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = table_lookup(env, Value::from_bits(hash as u64), key, false, ne).map(|value| {
        unsafe { found.write(value.is_some()) };
        value.unwrap_or(Value::NIL)
    });
    unsafe { write_value_outcome(outcome, payload) }
}

/// A copy of `hash` flagged as ruby2_keywords, so it passes as keywords.
pub(crate) fn ruby2_keywords_hash(env: *mut c_void, hash: Value, ne: *mut c_void) -> RubyResult<Value> {
    let copy = unsafe { crate::object::duplicate_value(env, hash, ne) }?;
    unsafe { nat_rust_hash_ruby2_keywords_flag(copy).write(true) };
    Ok(copy)
}

unsafe fn nat_rust_hash_duplicate(env: *mut c_void, hash: *mut c_void, ne: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::object::duplicate_value(env, Value::from_bits(hash as u64), ne), payload) }
}

// A new Hash for to_h with a block, and the source's iteration handle.
unsafe fn nat_rust_hash_prepare_to_h(source: *mut c_void, handle: *mut HashIterationHandle, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = create_hash(ne).map(|destination| {
        unsafe { handle.write(iteration_handle(Value::from_bits(source as u64))) };
        destination
    });
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_hash_merge_source(env: *mut c_void, argument: Value, source: *mut HashIterationHandle, ne: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::value::coerce_value(env, argument, crate::value::ValueConversion::Hash, ne).map(|hash| {
        unsafe { source.write(iteration_handle(hash)) };
        0
    });
    unsafe { write_outcome(outcome, payload) }
}

// The [key, value] that a to_h block returns, converted with to_ary.
unsafe fn nat_rust_hash_coerce_pair(env: *mut c_void, pair: Value, key: *mut Value, value: *mut Value, ne: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = (|| {
        let mut result = pair;
        if !unsafe { crate::object::is_array(result) } && crate::responds_to(env, result, c"to_ary", ne)? {
            result = crate::value::coerce_value(env, result, crate::value::ValueConversion::Array, ne)?;
        }
        let Some(array) = crate::array_object::ArrayHandle::from_value(result) else {
            return raise(env, c"TypeError", &[Part::Text(b"wrong element type "), Part::ClassOf(result), Part::Text(b" (expected array)")], ne);
        };
        if array.len() != 2 {
            return raise(env, c"ArgumentError", &[Part::Text(b"element has wrong array length (expected 2, was "), Part::Unsigned(array.len() as u64), Part::Text(b")")], ne);
        }
        unsafe {
            key.write(array.get(0).unwrap_or(Value::NIL));
            value.write(array.get(1).unwrap_or(Value::NIL));
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}
crate::rust_method::rust_method!(nat_rust_hash_delete, |env, h, args, _, block, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    if let Some(value) = table_lookup(env, h, args.get(0), true, ne)? {
        return Ok(value);
    }
    if block.is_null() {
        return Ok(Value::NIL);
    }
    unsafe { Block::new(env, block, ne) }.run(&[])
});
crate::rust_method::rust_method!(nat_rust_hash_key_p, |env, h, args, _, _, ne| {
    Ok(Value::from_bool(table_lookup(env, h, args.get(0), false, ne)?.is_some()))
});
crate::rust_method::rust_method!(nat_rust_hash_set_default_proc_method, |env, h, args, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    let value = args.get(0);
    let defaults = unsafe { nat_rust_hash_defaults_of(h) }.cast_mut().cast();
    if value.is_nil() {
        unsafe { nat_rust_hash_set_default_proc(defaults, Value::NIL) };
        return Ok(value);
    }
    let mut proc = value;
    if crate::responds_to(env, value, c"to_proc", ne)? {
        proc = crate::send_with_arguments(env, value, c"to_proc", &[], ne)?;
    }
    if unsafe { crate::object::nat_rust_value_type(proc) } != crate::object::PROC {
        let message = crate::format_start(c"wrong default_proc type ", ne)?;
        let class = crate::send_with_arguments(env, proc, c"class", &[], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" (expected Proc)", ne)?], ne)?;
        let error = crate::top_level_constant(env, c"TypeError", ne)?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    let lambda = crate::send_with_arguments(env, proc, c"lambda?", &[], ne)?.is_truthy();
    let arity = crate::send_with_arguments(env, proc, c"arity", &[], ne)?;
    if lambda && arity.as_fixnum() != Some(2) {
        let message = crate::format_start(c"default_proc takes two arguments (2 for ", ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, arity, c"to_s", &[], ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c")", ne)?], ne)?;
        let error = crate::top_level_constant(env, c"TypeError", ne)?;
        let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    unsafe { nat_rust_hash_set_default_proc(defaults, proc) };
    Ok(value)
});


fn defaults_mut(hash: Value) -> *mut HashDefault {
    unsafe { nat_rust_hash_defaults_of(hash) }.cast_mut().cast()
}

fn clear_table(hash: Value) {
    let handle = table_handle(hash);
    unsafe {
        let head = handle.head.read();
        if !head.is_null() {
            nat_rust_hash_clear_links(head, handle.data_offset());
        }
        nat_rust_hash_table_clear(handle.table);
        handle.head.write(core::ptr::null_mut());
    }
}

fn copy_entries(env: *mut c_void, source: Value, destination: Value, omit_nil: bool, ne: *mut c_void) -> RubyResult<()> {
    let (from, to) = (iteration_handle(source), table_handle(destination));
    hash_outcome(|p| unsafe { nat_rust_hash_copy_entries(env, &from, &to, omit_nil, ne, p) })?;
    Ok(())
}

crate::rust_method::rust_method!(nat_rust_hash_compact, |env, h, _, _, _, ne| {
    let _lock = crate::gc::GcLock::new();
    let result = hash_outcome(|p| unsafe { nat_rust_hash_new_with_identity(compares_by_identity(h), ne, p) })?;
    unsafe { nat_rust_hash_copy_default(defaults_mut(result), defaults_mut(h)) };
    copy_entries(env, h, result, true, ne)?;
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_hash_replace, |env, h, args, _, _, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    let other = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::Hash, ne)?;
    if other.to_bits() == h.to_bits() {
        return Ok(h);
    }
    let _lock = crate::gc::GcLock::new();
    clear_table(h);
    unsafe { nat_rust_hash_set_identity(h, compares_by_identity(other)) };
    copy_entries(env, other, h, false, ne)?;
    unsafe { nat_rust_hash_copy_default(defaults_mut(h), defaults_mut(other)) };
    Ok(h)
});
crate::rust_method::rust_method!(nat_rust_hash_initialize, |env, h, args, keywords, block, ne| {
    crate::assert_not_frozen(env, h, ne)?;
    if let Some(capacity) = keywords.get(0) {
        let size = crate::value::coerce_value(env, capacity, crate::value::ValueConversion::Integer, ne)?;
        let Some(size) = size.as_fixnum() else {
            return crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", ne);
        };
        if size > 0 {
            let _lock = crate::gc::GcLock::new();
            let handle = table_handle(h);
            if !unsafe { nat_rust_hash_table_reserve(handle.table, size as usize, handle.data_offset()) } {
                return crate::integer_methods::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
            }
        }
    }
    if !block.is_null() {
        if args.len() > 0 {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"wrong number of arguments (given 1, expected 0)", ne);
        }
        let proc = crate::proc_object::proc_from_block(block, false, ne)?;
        unsafe { nat_rust_hash_set_default_proc(defaults_mut(h), proc) };
    } else {
        let value = if args.len() > 0 { args.get(0) } else { Value::NIL };
        unsafe { nat_rust_hash_set_default(defaults_mut(h), value) };
    }
    Ok(h)
});


fn hash_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::HASH {
        return Ok(value);
    }
    let message = crate::format_start(c"", ne)?;
    let class = crate::send_with_arguments(env, value, c"class", &[], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, class, c"inspect", &[], ne)?], ne)?;
    crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" can't be coerced into Hash", ne)?], ne)?;
    let error = crate::top_level_constant(env, c"TypeError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

crate::rust_method::rust_method!(nat_rust_hash_square_new, |env, class, args, _, _, ne| {
    use crate::object::{nat_rust_value_type, ARRAY, HASH};
    if args.len() == 1 {
        let mut value = args.get(0);
        if unsafe { nat_rust_value_type(value) } != HASH && crate::responds_to(env, value, c"to_hash", ne)? {
            value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Hash, ne)?;
        }
        if unsafe { nat_rust_value_type(value) } == HASH {
            let identity = compares_by_identity(value);
            let result = hash_outcome(|p| unsafe { nat_rust_hash_new_of_class(class, identity, ne, p) })?;
            copy_entries(env, value, result, false, ne)?;
            if identity {
                rebuild_hash(env, result, false, ne)?;
            }
            return Ok(result);
        }
        if unsafe { nat_rust_value_type(value) } != ARRAY && crate::responds_to(env, value, c"to_ary", ne)? {
            value = crate::value::coerce_value(env, value, crate::value::ValueConversion::Array, ne)?;
        }
        if unsafe { nat_rust_value_type(value) } == ARRAY {
            let result = hash_outcome(|p| unsafe { nat_rust_hash_new_of_class(class, false, ne, p) })?;
            let rows = value;
            hash_outcome(|p| unsafe { nat_rust_hash_construct_pairs(env, hash_pointer(result), &rows, ne, p) })?;
            return Ok(result);
        }
    }
    if args.len() % 2 != 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"odd number of arguments for Hash", ne);
    }
    let result = hash_outcome(|p| unsafe { nat_rust_hash_new_of_class(class, false, ne, p) })?;
    hash_outcome(|p| unsafe { nat_rust_hash_construct_args(env, hash_pointer(result), args.frame(), args.len(), ne, p) })?;
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash_p, |env, _, args, _, _, ne| {
    let hash = hash_argument(env, args.get(0), ne)?;
    Ok(Value::from_bool(unsafe { nat_rust_hash_ruby2_keywords_flag(hash).read() }))
});
crate::rust_method::rust_method!(nat_rust_hash_ruby2_keywords_hash, |env, _, args, _, _, ne| {
    let hash = hash_argument(env, args.get(0), ne)?;
    let copy = unsafe { crate::object::duplicate_value(env, hash, ne) }?;
    unsafe { nat_rust_hash_ruby2_keywords_flag(copy).write(true) };
    Ok(copy)
});

unsafe fn hash_invalid_pair_type(env: *mut c_void, pair: Value, index: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let parts = [Part::Text(b"wrong element type "), Part::Describe(pair), Part::Text(b" at "), Part::Integer(index as i64), Part::Text(b" (expected array)")];
        raise(env, c"ArgumentError", &parts, native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn hash_invalid_pair_size(env: *mut c_void, size: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"invalid number of elements ("), Part::Integer(size as i64), Part::Text(b" for 1..2)")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// How Hash#inspect shows a key or value. Symbol keys become labels
// (`key: value`), quoted when the name needs it.
fn render_inspection(env: *mut c_void, item: Value, key: bool, label: &mut bool, native_exception: *mut c_void) -> RubyResult<Value> {
    *label = key && unsafe { crate::object::nat_rust_value_type(item) } == crate::object::SYMBOL;
    if *label {
        let inspected = send_with_arguments(env, item, c"inspect", &[], native_exception)?;
        let pointer = inspected.to_bits() as *mut c_void;
        let length = unsafe { crate::string_object::string_length_at(pointer) };
        if length > 1 && unsafe { crate::string_object::string_bytes_address(pointer).add(1).read() } == b'"' {
            return crate::string_object::copy_string_span(pointer, 1, length.wrapping_sub(1), native_exception);
        }
        return send_with_arguments(env, item, c"to_s", &[], native_exception);
    }
    let mut rendered = send_with_arguments(env, item, c"inspect", &[], native_exception)?;
    if unsafe { crate::object::is_string(rendered) } {
        return Ok(rendered);
    }
    rendered = if crate::responds_to(env, rendered, c"to_s", native_exception)? {
        send_with_arguments(env, rendered, c"to_s", &[], native_exception)?
    } else {
        crate::format_start(c"?", native_exception)?
    };
    if !unsafe { crate::object::is_string(rendered) } {
        rendered = crate::kernel_module::default_inspect(env, rendered, native_exception)?;
    }
    Ok(rendered)
}

// Hash#to_h without a block: the receiver, or a plain Hash copy of a
// subclass instance.
fn to_h_without_block(env: *mut c_void, source: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let source = Value::from_bits(source as u64);
    let base = Value::from_bits(unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Hash) } as u64);
    if crate::object::real_class(source).to_bits() == base.to_bits() {
        return Ok(source);
    }
    let copy = crate::object::copy_cell(env, source, native_exception)?;
    crate::object::set_class(copy, base);
    Ok(copy)
}

fn key_error(env: *mut c_void, hash: *mut c_void, key: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let message = crate::format_start(c"key not found: ", native_exception)?;
    let inspected = send_with_arguments(env, key, c"inspect", &[], native_exception)?;
    send_with_arguments(env, message, c"<<", &[inspected], native_exception)?;
    let options = create_hash(native_exception)?;
    store_entry(env, options, crate::value::intern_method_name(c"receiver", native_exception)?, Value::from_bits(hash as u64), native_exception)?;
    store_entry(env, options, crate::value::intern_method_name(c"key", native_exception)?, key, native_exception)?;
    let arguments = [message, options];
    let source = crate::args::ArgsSource::tagged(&arguments);
    let frame = unsafe { crate::args::Args::push(&source, arguments.len(), true, native_exception) }?;
    let class = crate::top_level_constant(env, c"KeyError", native_exception)?;
    let exception = crate::send_frame(env, class, c"new", &frame, native_exception)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }
}

unsafe extern "C" fn hash_size_block(_: *mut c_void, hash: Value, _: Value, _: *mut c_void, payload: *mut u64) -> Status {
    unsafe { payload.write(Value::from_nonnegative_fixnum(hash_len(hash)).to_bits()) };
    Status::Ok
}
