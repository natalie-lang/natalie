use crate::{nat_rust_visit_value, Status, Value};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;

extern "C" {
    fn realloc(address: *mut c_void, bytes: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
    fn memcpy(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
}

// The C++ wrapper initializes the descriptor to zero and may move it with
// exclusive access. Only the first `size` slots are initialized and traced.
#[repr(C)]
pub(crate) struct ArrayStorage {
    size: usize,
    capacity: usize,
    data: *mut Value,
}

pub(crate) const MAX_CAPACITY: usize = (isize::MAX as usize) / size_of::<Value>();

fn byte_len(count: usize) -> usize {
    count.wrapping_mul(size_of::<Value>())
}

impl ArrayStorage {
    pub(crate) const fn empty() -> Self {
        Self { size: 0, capacity: 0, data: ptr::null_mut() }
    }

    pub(crate) fn push(&mut self, value: Value) {
        unsafe { self.insert(self.size, value) };
    }

    pub(crate) fn len(&self) -> usize {
        self.size
    }

    pub(crate) fn data_pointer(&self) -> *const Value {
        self.data
    }

    // Drops the values past `size`; a larger size changes nothing.
    pub(crate) fn truncate(&mut self, size: usize) {
        if size < self.size {
            self.size = size;
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        if index < self.size {
            Some(unsafe { self.get_unchecked(index) })
        } else {
            None
        }
    }

    // The caller must provide an index in the initialized prefix.
    pub(crate) unsafe fn get_unchecked(&self, index: usize) -> Value {
        unsafe { self.data.add(index).read() }
    }

    // The caller must provide an index in the initialized prefix.
    pub(crate) unsafe fn replace(&mut self, index: usize, value: Value) {
        unsafe { self.data.add(index).write(value) };
    }

    // The caller must provide two indices in the initialized prefix.
    pub(crate) unsafe fn swap(&mut self, left: usize, right: usize) {
        let left_value = unsafe { self.get_unchecked(left) };
        let right_value = unsafe { self.get_unchecked(right) };
        unsafe {
            self.replace(left, right_value);
            self.replace(right, left_value);
        }
    }

    // The caller must provide a range within the initialized prefix.
    unsafe fn reverse(&mut self, start: usize, end: usize) {
        let half = end.wrapping_sub(start) / 2;
        let mut index = 0;
        while index < half {
            let left = start.wrapping_add(index);
            let right = end.wrapping_sub(1).wrapping_sub(index);
            unsafe { self.swap(left, right) };
            index = index.wrapping_add(1);
        }
    }

    fn reserve(&mut self, capacity: usize) {
        if capacity <= self.capacity {
            return;
        }
        if capacity > MAX_CAPACITY {
            unsafe { abort() };
        }
        let bytes = byte_len(capacity);
        let data = unsafe { realloc(self.data.cast(), bytes) }.cast::<Value>();
        if data.is_null() {
            unsafe { abort() };
        }
        self.data = data;
        self.capacity = capacity;
    }

    fn grow(&mut self, required: usize) {
        if required > self.capacity {
            let doubled = self.capacity.wrapping_mul(2).min(MAX_CAPACITY);
            self.reserve(required.max(doubled));
        }
    }

    // The caller must provide an index within or immediately after the prefix.
    unsafe fn insert(&mut self, index: usize, value: Value) {
        let size = self.size;
        self.grow(size.wrapping_add(1));
        unsafe {
            let slot = self.data.add(index);
            if index != size {
                memmove(slot.add(1).cast(), slot.cast(), byte_len(size.wrapping_sub(index)));
            }
            slot.write(value);
        }
        self.size = size.wrapping_add(1);
    }

    fn erase(&mut self, start: usize, end: usize) {
        let end = end.min(self.size);
        if start >= end {
            return;
        }
        let tail = self.size.wrapping_sub(end);
        if tail != 0 {
            unsafe {
                memmove(self.data.add(start).cast(), self.data.add(end).cast(), byte_len(tail))
            };
        }
        self.size = start.wrapping_add(tail);
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(Value) -> bool) {
        let mut retained = 0;
        let mut index = 0;
        while index < self.size {
            let value = unsafe { self.get_unchecked(index) };
            if keep(value) {
                unsafe { self.replace(retained, value) };
                retained = retained.wrapping_add(1);
            }
            index = index.wrapping_add(1);
        }
        self.size = retained;
    }
}

pub(crate) fn resolve_index(size: usize, index: i64) -> Option<usize> {
    let index = if index < 0 {
        // The magnitude also fits in u64 when index is i64::MIN.
        let magnitude = index.unsigned_abs();
        if magnitude > size as u64 {
            return None;
        }
        (size as u64).wrapping_sub(magnitude)
    } else {
        index as u64
    };
    if index < size as u64 {
        Some(index as usize)
    } else {
        None
    }
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_array_resolve_index(size: usize, index: i64) -> i64 {
    resolve_index(size, index).map_or(-1, |index| index as i64)
}

// These tags match ArraySliceEnd in the C++ entry point.
const SLICE_LENGTH: u8 = 0;
const SLICE_INCLUSIVE: u8 = 1;
const SLICE_EXCLUSIVE: u8 = 2;

#[repr(C)]
pub(crate) struct SliceBounds {
    pub(crate) start: usize,
    pub(crate) count: usize,
}

#[repr(u8)]
pub(crate) enum SliceResult {
    Invalid = 0,
    Valid = 1,
    Overflow = 2,
}

fn slice_bounds(
    size: usize,
    start: i64,
    end: i64,
    end_kind: u8,
    remove: bool,
) -> Result<SliceBounds, SliceResult> {
    let start = if start == size as i64 {
        size
    } else {
        resolve_index(size, start).ok_or(SliceResult::Invalid)?
    };
    let length = match end_kind {
        SLICE_LENGTH => {
            if end < 0 {
                return Err(SliceResult::Invalid);
            }
            end
        }
        SLICE_INCLUSIVE | SLICE_EXCLUSIVE => {
            range_width(size, start as i64, end, end_kind == SLICE_INCLUSIVE)
        }
        _ => return Err(SliceResult::Invalid),
    };
    if remove && (start as i64).checked_add(length).is_none() {
        return Err(SliceResult::Overflow);
    }
    let count = (length as u64).min(size.wrapping_sub(start) as u64) as usize;
    Ok(SliceBounds { start, count })
}

pub(crate) fn range_width(size: usize, start: i64, end: i64, inclusive: bool) -> i64 {
    let end = if end < 0 { end.wrapping_add(size as i64) } else { end };
    // MRI forms the signed exclusive endpoint before clamping length.
    end.wrapping_add(i64::from(inclusive)).wrapping_sub(start).max(0)
}

fn assignment_start(size: usize, start: i64) -> Option<usize> {
    if start < 0 {
        resolve_index(size, start)
    } else {
        usize::try_from(start).ok()
    }
}

/// # Safety
///
/// Both output slots must be writable. Size is the length of a live array.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_assignment_range(
    size: usize,
    start: i64,
    end: i64,
    inclusive: bool,
    resolved: *mut i64,
    width: *mut i64,
) -> bool {
    let Some(start) = assignment_start(size, start) else {
        return false;
    };
    unsafe {
        resolved.write(start as i64);
        width.write(range_width(size, start as i64, end, inclusive));
    }
    true
}

#[repr(u8)]
pub(crate) enum AssignmentResult {
    Ok = 0,
    NegativeLength = 1,
    StartOutOfRange = 2,
    IndexTooLarge = 3,
    ArrayTooLarge = 4,
    Frozen = 5,
}

/// # Safety
///
/// The receiver must be live and exclusively accessible. A non-null
/// replacement is either the receiver itself or a distinct live buffer
/// that stays unchanged for the duration of the splice.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_splice(
    storage: *mut ArrayStorage,
    start: i64,
    width: i64,
    replacement: *const ArrayStorage,
    scalar: Value,
    frozen: bool,
) -> AssignmentResult {
    if width < 0 {
        return AssignmentResult::NegativeLength;
    }
    let size = unsafe { (*storage).size };
    let Some(start) = assignment_start(size, start) else {
        return AssignmentResult::StartOutOfRange;
    };
    let (source, count) = if replacement.is_null() {
        (ptr::addr_of!(scalar), 1)
    } else {
        unsafe { ((*replacement).data.cast_const(), (*replacement).size) }
    };
    unsafe {
        splice_words(
            storage,
            start,
            width as u64,
            source,
            count,
            ptr::eq(storage, replacement),
            frozen,
        )
    }
}

// The caller has validated the lifetime of the receiver and replacement words.
unsafe fn splice_words(
    storage: *mut ArrayStorage,
    start: usize,
    width: u64,
    mut source: *const Value,
    count: usize,
    aliases: bool,
    frozen: bool,
) -> AssignmentResult {
    if start >= MAX_CAPACITY {
        return AssignmentResult::IndexTooLarge;
    }
    let size = unsafe { (*storage).size };
    let remaining = size.saturating_sub(start);
    let removed = width.min(remaining as u64) as usize;
    let tail = remaining.wrapping_sub(removed);
    if count > MAX_CAPACITY {
        return AssignmentResult::ArrayTooLarge;
    }
    // Each summand is now bounded by MAX_CAPACITY, below usize::MAX / 3.
    let after_replacement = start.wrapping_add(count);
    let new_size = after_replacement.wrapping_add(tail);
    if new_size > MAX_CAPACITY {
        return AssignmentResult::ArrayTooLarge;
    }
    if frozen {
        return AssignmentResult::Frozen;
    }

    let mut snapshot = ptr::null_mut();
    if count != 0 && aliases {
        // Growing the receiver or moving its tail would invalidate this source.
        snapshot = unsafe { realloc(ptr::null_mut(), byte_len(count)) };
        if snapshot.is_null() {
            unsafe { abort() };
        }
        unsafe { memcpy(snapshot, source.cast(), byte_len(count)) };
        source = snapshot.cast();
    }

    let storage = unsafe { &mut *storage };
    storage.grow(new_size);
    if tail != 0 && count != removed {
        let after_removed = start.wrapping_add(removed);
        unsafe {
            memmove(
                storage.data.add(after_replacement).cast(),
                storage.data.add(after_removed).cast(),
                byte_len(tail),
            )
        };
    }
    let mut index = size;
    while index < start {
        unsafe { storage.data.add(index).write(Value::NIL) };
        index = index.wrapping_add(1);
    }
    if count != 0 {
        unsafe { memcpy(storage.data.add(start).cast(), source.cast(), byte_len(count)) };
    }
    storage.size = new_size;
    if !snapshot.is_null() {
        unsafe { free(snapshot) };
    }
    AssignmentResult::Ok
}

/// # Safety
///
/// The receiver must be live and exclusively accessible. The initialized
/// argument words must be live in a buffer distinct from the receiver.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_insert_args(
    storage: *mut ArrayStorage,
    index: i64,
    values: *const Value,
    count: usize,
    frozen: bool,
) -> AssignmentResult {
    let start = if index < 0 {
        // Insertion's negative indices count the space after the last item.
        (unsafe { (*storage).size } as i64).wrapping_add(1).wrapping_add(index)
    } else {
        index
    };
    if start < 0 {
        return AssignmentResult::StartOutOfRange;
    }
    unsafe { splice_words(storage, start as usize, 0, values, count, false, frozen) }
}

/// # Safety
///
/// The caller must supply a storage length and a writable bounds slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_slice_bounds(
    size: usize,
    start: i64,
    end: i64,
    end_kind: u8,
    remove: bool,
    bounds: *mut SliceBounds,
) -> SliceResult {
    match slice_bounds(size, start, end, end_kind, remove) {
        Ok(slice) => {
            unsafe { bounds.write(slice) };
            SliceResult::Valid
        }
        Err(result) => result,
    }
}

#[repr(u8)]
pub(crate) enum SequenceSliceResult {
    Invalid = 0,
    Valid = 1,
    OutOfRange = 2,
    ZeroStep = 3,
}

fn copy_sequence(
    source: &ArrayStorage,
    destination: &mut ArrayStorage,
    begin: Option<i64>,
    end: Option<i64>,
    step: i64,
    exclude_end: bool,
) -> SequenceSliceResult {
    let size = source.len() as i64;
    let (lower, upper, exclude_upper) = if step < 0 {
        // For a descending slice, exclude the lower endpoint before
        // interpreting negative indices relative to the array length.
        let lower = end.map(|end| end.wrapping_add(i64::from(exclude_end)));
        (lower, begin, exclude_end && end.is_none())
    } else {
        (begin, end, exclude_end)
    };
    let lower = lower.unwrap_or(0);
    let lower = if lower < 0 { lower.wrapping_add(size) } else { lower };
    let strided = step.unsigned_abs() > 1;
    if lower < 0 || lower > size {
        return if strided {
            SequenceSliceResult::OutOfRange
        } else {
            SequenceSliceResult::Invalid
        };
    }

    let upper = match upper {
        Some(value) => {
            let value = if value < 0 { value.wrapping_add(size) } else { value };
            value.wrapping_add(i64::from(!exclude_upper))
        }
        None => size,
    };
    if strided && upper.saturating_sub(lower) > size {
        return SequenceSliceResult::OutOfRange;
    }
    let upper = upper.min(size);
    if lower >= upper {
        return SequenceSliceResult::Valid;
    }
    if step == 0 {
        return SequenceSliceResult::ZeroStep;
    }

    let mut index = if step < 0 { upper.wrapping_sub(1) } else { lower };
    while index >= lower && index < upper {
        let value = unsafe { source.get_unchecked(index as usize) };
        unsafe { destination.insert(destination.size, value) };
        index = index.saturating_add(step);
    }
    SequenceSliceResult::Valid
}

/// # Safety
///
/// Source and destination must be distinct live buffers, and the destination
/// must be empty and exclusively accessible. Each non-null bound points to
/// an initialized signed index.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_copy_sequence(
    source: *const ArrayStorage,
    destination: *mut ArrayStorage,
    begin: *const i64,
    end: *const i64,
    step: i64,
    exclude_end: bool,
) -> SequenceSliceResult {
    let begin = unsafe { begin.as_ref() }.copied();
    let end = unsafe { end.as_ref() }.copied();
    unsafe { copy_sequence(&*source, &mut *destination, begin, end, step, exclude_end) }
}

/// # Safety
///
/// The descriptor and its initialized elements must be live during lookup.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_at(
    storage: *const ArrayStorage,
    index: i64,
) -> Value {
    let storage = unsafe { &*storage };
    resolve_index(storage.len(), index)
        .and_then(|index| storage.get(index))
        .unwrap_or(Value::NIL)
}

/// # Safety
///
/// The descriptor and its initialized elements must stay live and unchanged
/// during visitation. The visitor and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_array_storage(
    storage: *const ArrayStorage,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let storage = unsafe { &*storage };
    let mut index = 0;
    while index < storage.size {
        let value = unsafe { storage.data.add(index).read() };
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

// Each mutable descriptor must be live and exclusively accessible during
// the operation. The C++ wrapper establishes the index bounds and lifetime.

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_reserve(
    storage: *mut ArrayStorage,
    required: usize,
) {
    unsafe { &mut *storage }.grow(required);
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_copy_from(
    storage: *mut ArrayStorage,
    source: *const Value,
    count: usize,
) {
    let storage = unsafe { &mut *storage };
    storage.reserve(count);
    if count != 0 {
        // The source is a separate buffer with at least count live elements.
        unsafe { memcpy(storage.data.cast(), source.cast(), byte_len(count)) };
    }
    storage.size = count;
}

/// # Safety
/// Both descriptors must be live. The destination needs exclusive access,
/// and the source must stay readable during the copy. They may be identical.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_replace(
    destination: *mut ArrayStorage,
    source: *const ArrayStorage,
) {
    if !ptr::eq(destination, source) {
        let source = unsafe { &*source };
        unsafe { nat_rust_array_storage_copy_from(destination, source.data, source.len()) };
    }
}

/// # Safety
/// Both descriptors must be initialized and exclusively accessible. They may
/// be identical. Each distinct descriptor owns its buffer.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_move(
    destination: *mut ArrayStorage,
    source: *mut ArrayStorage,
) {
    if ptr::eq(destination, source) {
        return;
    }
    let empty = ArrayStorage::empty();
    unsafe {
        let previous = (*destination).data;
        destination.write(source.read());
        source.write(empty);
        free(previous.cast());
    }
}

// An Array is an object header followed by its ArrayStorage. Rust lays the
// object out itself; array_object.hpp reaches the storage through
// `nat_rust_array_storage_of`.
const ARRAY_STORAGE_OFFSET: usize = 48;
const ARRAY_SIZE: usize = ARRAY_STORAGE_OFFSET + core::mem::size_of::<ArrayStorage>();

/// The storage of an Array.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_array_storage_of(array: *const c_void) -> *mut ArrayStorage {
    array.cast::<u8>().wrapping_add(ARRAY_STORAGE_OFFSET).cast_mut().cast()
}

/// An empty Array of class `klass` with room for `capacity` elements.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_allocate_array(klass: Value, capacity: usize, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::ARRAY, ARRAY_SIZE, native_exception).map(|cell| {
        let storage = nat_rust_array_storage_of(cell.cast());
        unsafe {
            storage.write(ArrayStorage::empty());
            (*storage).grow(capacity);
        }
        Value::from_bits(cell as u64)
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// Array.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_array(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    unsafe { nat_rust_allocate_array(klass, 10, native_exception, payload) }
}

/// A copy of an Array for dup and clone.
///
/// # Safety
///
/// `source` is a live Array and the outcome slots writable.
pub(crate) unsafe extern "C" fn copy_array(_env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    let _lock = crate::gc::GcLock::new();
    let klass = Value::from_bits(unsafe { crate::object::nat_rust_value_class(source) } as u64);
    let elements = unsafe { &*nat_rust_array_storage_of(source.to_bits() as *const c_void) };
    let status = unsafe { nat_rust_allocate_array(klass, elements.len(), native_exception, payload) };
    if !matches!(status, crate::Status::Ok) {
        return status;
    }
    let copy = unsafe { payload.read() } as *mut c_void;
    unsafe { crate::object::nat_rust_copy_object_header(copy, source.to_bits() as *const c_void) };
    let storage = unsafe { &mut *nat_rust_array_storage_of(copy) };
    let mut index = 0;
    while let Some(value) = elements.get(index) {
        storage.push(value);
        index = index.wrapping_add(1);
    }
    crate::Status::Ok
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_array_storage_drop(nat_rust_array_storage_of(object)) };
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> crate::Status {
    unsafe { nat_rust_trace_array_storage(nat_rust_array_storage_of(object), visitor, native_exception, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_drop(storage: *mut ArrayStorage) {
    unsafe { free((*storage).data.cast()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_resize(
    storage: *mut ArrayStorage,
    size: usize,
    filler: Value,
) {
    let storage = unsafe { &mut *storage };
    storage.reserve(size);
    let mut index = storage.size;
    while index < size {
        unsafe { storage.data.add(index).write(filler) };
        index = index.wrapping_add(1);
    }
    storage.size = size;
}

/// # Safety
/// The storage must be live and exclusively accessible. Length must be at
/// most MAX_CAPACITY.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_initialize(
    storage: *mut ArrayStorage,
    length: usize,
    value: Value,
    by_block: bool,
) {
    if by_block {
        unsafe { (*storage).reserve(length) };
    } else {
        unsafe {
            (*storage).size = 0;
            nat_rust_array_storage_resize(storage, length, value);
        }
    }
}

/// # Safety
/// The storage must be live and exclusively accessible. The start must be
/// nonnegative.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_fill(
    storage: *mut ArrayStorage,
    start: usize,
    length: i64,
    value: Value,
    by_block: bool,
) -> bool {
    if length < 0 {
        return true;
    }
    let Some(end) = start.checked_add(length as usize) else {
        return false;
    };
    if start >= MAX_CAPACITY || end > MAX_CAPACITY {
        return false;
    }
    if end > unsafe { (*storage).len() } {
        unsafe { nat_rust_array_storage_resize(storage, end, Value::NIL) };
    }
    if !by_block {
        let mut index = start;
        while index < end {
            unsafe { (*storage).replace(index, value) };
            index = index.wrapping_add(1);
        }
    }
    true
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_insert(
    storage: *mut ArrayStorage,
    index: usize,
    value: Value,
) {
    unsafe { (*storage).insert(index, value) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_erase(
    storage: *mut ArrayStorage,
    start: usize,
    end: usize,
) {
    unsafe { (*storage).erase(start, end) };
}

/// # Safety
///
/// Storage must be exclusively accessible and the value slot writable.
/// False indicates an in-bounds removal was blocked by freezing.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_take_at(
    storage: *mut ArrayStorage,
    index: i64,
    frozen: bool,
    value: *mut Value,
) -> bool {
    let storage = unsafe { &mut *storage };
    let Some(index) = resolve_index(storage.len(), index) else {
        unsafe { value.write(Value::NIL) };
        return true;
    };
    if frozen {
        return false;
    }
    unsafe { value.write(storage.get_unchecked(index)) };
    storage.erase(index, index.wrapping_add(1));
    true
}

fn edge_bounds(size: usize, requested: u64, front: bool) -> SliceBounds {
    let count = requested.min(size as u64) as usize;
    let start = if front { 0 } else { size.wrapping_sub(count) };
    SliceBounds { start, count }
}

unsafe fn copy_bounds(
    storage: &ArrayStorage,
    destination: *mut ArrayStorage,
    bounds: &SliceBounds,
) {
    if bounds.count != 0 {
        unsafe {
            nat_rust_array_storage_copy_from(
                destination,
                storage.data.add(bounds.start),
                bounds.count,
            )
        };
    }
}

// Keep these tags in sync with ArrayPortion in the C++ bridge.
const PORTION_FIRST: u8 = 0;
const PORTION_LAST: u8 = 1;
pub(crate) const PORTION_DROP: u8 = 2;

/// # Safety
///
/// Both buffers must be live and distinct, and the destination must be empty
/// and exclusively accessible. The portion tag matches the C++ enum.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_copy_portion(
    storage: *const ArrayStorage,
    destination: *mut ArrayStorage,
    requested: u64,
    portion: u8,
) {
    let storage = unsafe { &*storage };
    let bounds = match portion {
        PORTION_FIRST => edge_bounds(storage.size, requested, true),
        PORTION_LAST => edge_bounds(storage.size, requested, false),
        PORTION_DROP => {
            let start = requested.min(storage.size as u64) as usize;
            SliceBounds { start, count: storage.size.wrapping_sub(start) }
        }
        _ => return,
    };
    unsafe { copy_bounds(storage, destination, &bounds) };
}

/// # Safety
///
/// Both buffers must be live and exclusively accessible. The destination
/// must be empty and distinct from the source.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_take_end(
    storage: *mut ArrayStorage,
    destination: *mut ArrayStorage,
    requested: u64,
    front: bool,
    frozen: bool,
) -> bool {
    let storage = unsafe { &mut *storage };
    let bounds = edge_bounds(storage.size, requested, front);
    if bounds.count == 0 {
        return true;
    }
    if frozen {
        return false;
    }

    unsafe { copy_bounds(storage, destination, &bounds) };
    storage.erase(bounds.start, bounds.start.wrapping_add(bounds.count));
    true
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_append(
    storage: *mut ArrayStorage,
    source: *const ArrayStorage,
    start: usize,
    count: usize,
) {
    let count = count.min(unsafe { (*source).size }.saturating_sub(start));
    if count == 0 {
        return;
    }
    let self_append = ptr::eq(storage, source);
    let storage = unsafe { &mut *storage };
    let size = storage.size;
    let new_size = size.wrapping_add(count);
    storage.grow(new_size);
    let source_data = if self_append {
        storage.data
    } else {
        unsafe { (*source).data }
    };
    // Even for self-append, the source ends before the appended range starts.
    unsafe {
        memcpy(storage.data.add(size).cast(), source_data.add(start).cast(), byte_len(count))
    };
    storage.size = new_size;
}

/// The source is a contiguous range of live values. When it points inside
/// the destination, retain its offset across any allocation.
pub(crate) unsafe fn append_values(storage: *mut ArrayStorage, source: *const Value, count: usize) {
    if count == 0 {
        return;
    }
    let offset = source.addr().wrapping_sub(unsafe { (*storage).data.addr() });
    let size = unsafe { (*storage).size };
    if offset < byte_len(size) {
        const VALUE_SHIFT: u32 = size_of::<Value>().trailing_zeros();
        unsafe { nat_rust_array_storage_append(storage, storage, offset >> VALUE_SHIFT, count) };
        return;
    }

    let storage = unsafe { &mut *storage };
    let new_size = size.wrapping_add(count);
    storage.grow(new_size);
    unsafe { memcpy(storage.data.add(size).cast(), source.cast(), byte_len(count)) };
    storage.size = new_size;
}

/// # Safety
/// The buffers must be live and distinct. The destination must be exclusively
/// accessible, and the source must not change during the copy.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_append_padded(
    destination: *mut ArrayStorage,
    source: *const ArrayStorage,
    start: usize,
    count: usize,
) -> bool {
    let Some(size) = (unsafe { (*destination).len() }).checked_add(count) else {
        return false;
    };
    if size > MAX_CAPACITY {
        return false;
    }
    unsafe {
        (*destination).grow(size);
        nat_rust_array_storage_append(destination, source, start, count);
        nat_rust_array_storage_resize(destination, size, Value::NIL);
    }
    true
}

/// # Safety
///
/// The destination must be live, empty, exclusively accessible, and distinct
/// from both live sources. The two sources may be the same buffer.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_concat_copy(
    destination: *mut ArrayStorage,
    left: *const ArrayStorage,
    right: *const ArrayStorage,
) -> bool {
    let left_size = unsafe { (*left).len() };
    let right_size = unsafe { (*right).len() };
    let total = left_size.wrapping_add(right_size);
    if total > MAX_CAPACITY {
        return false;
    }
    unsafe {
        (*destination).reserve(total);
        nat_rust_array_storage_append(destination, left, 0, left_size);
        nat_rust_array_storage_append(destination, right, 0, right_size);
    }
    true
}

/// # Safety
///
/// Both buffers must be live and distinct, and the destination must be empty
/// and exclusively accessible.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_repeat(
    destination: *mut ArrayStorage,
    source: *const ArrayStorage,
    times: u64,
) -> bool {
    let size = unsafe { (*source).len() };
    let Some(total) = (size as u64).checked_mul(times) else {
        return false;
    };
    if total > MAX_CAPACITY as u64 {
        return false;
    }
    if total == 0 {
        return true;
    }

    let total = total as usize;
    let destination = unsafe { &mut *destination };
    destination.reserve(total);
    let data = destination.data;
    unsafe { memcpy(data.cast(), (*source).data.cast(), byte_len(size)) };
    let mut filled = size;
    // Each copy can reuse the whole initialized prefix up to the remaining size.
    while filled < total {
        let count = filled.min(total.wrapping_sub(filled));
        unsafe { memcpy(data.add(filled).cast(), data.cast(), byte_len(count)) };
        filled = filled.wrapping_add(count);
    }
    destination.size = total;
    true
}

/// # Safety
///
/// The source and destination must be valid, distinct buffers. The destination
/// must be exclusively accessible during the copy.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_copy_non_nil(
    source: *const ArrayStorage,
    destination: *mut ArrayStorage,
) {
    let source = unsafe { &*source };
    let destination = unsafe { &mut *destination };
    let mut index = 0;
    while let Some(value) = source.get(index) {
        if !value.is_nil() {
            unsafe { destination.insert(destination.size, value) };
        }
        index = index.wrapping_add(1);
    }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_compact(storage: *mut ArrayStorage) -> bool {
    let storage = unsafe { &mut *storage };
    let mut read = 0;
    let mut write = 0;
    while let Some(value) = storage.get(read) {
        if !value.is_nil() {
            if write != read {
                unsafe { storage.replace(write, value) };
            }
            write = write.wrapping_add(1);
        }
        read = read.wrapping_add(1);
    }
    storage.size = write;
    write != read
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_reverse(storage: *mut ArrayStorage) {
    let storage = unsafe { &mut *storage };
    unsafe { storage.reverse(0, storage.size) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_rotate(storage: *mut ArrayStorage, count: i64) {
    let storage = unsafe { &mut *storage };
    // Take the magnitude without signed overflow, including for i64::MIN.
    let Some(offset) = count.unsigned_abs().checked_rem(storage.size as u64) else {
        return;
    };
    if offset != 0 {
        let offset = offset as usize;
        let split = if count < 0 {
            storage.size.wrapping_sub(offset)
        } else {
            offset
        };
        unsafe {
            storage.reverse(0, split);
            storage.reverse(split, storage.size);
            storage.reverse(0, storage.size);
        }
    }
}
