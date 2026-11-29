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

// Only the first `size` slots are initialized and traced.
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

    pub(crate) fn grow(&mut self, required: usize) {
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

    pub(crate) fn erase(&mut self, start: usize, end: usize) {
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

const SLICE_LENGTH: u8 = 0;
const SLICE_INCLUSIVE: u8 = 1;
const SLICE_EXCLUSIVE: u8 = 2;

#[repr(C)]
pub(crate) struct SliceBounds {
    pub(crate) start: usize,
    pub(crate) count: usize,
}

pub(crate) enum SliceResult {
    Invalid,
    Overflow,
}

pub(crate) fn slice_bounds(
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
/// The resolved start and width of a range assignment, or None when the
/// start is before the beginning of the array.
pub(crate) fn assignment_range(size: usize, start: i64, end: i64, inclusive: bool) -> Option<(i64, i64)> {
    let start = assignment_start(size, start)?;
    Some((start as i64, range_width(size, start as i64, end, inclusive)))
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

/// What a splice writes into the gap.
pub(crate) enum Replacement<'a> {
    Value(Value),
    /// The receiver's own elements, as read before the splice.
    Itself,
    Array(&'a ArrayStorage),
}

#[repr(u8)]
pub(crate) enum SequenceSliceResult {
    Invalid = 0,
    Valid = 1,
    OutOfRange = 2,
    ZeroStep = 3,
}

pub(crate) const PORTION_FIRST: u8 = 0;
pub(crate) const PORTION_LAST: u8 = 1;
pub(crate) const PORTION_DROP: u8 = 2;

/// An Array that refused a change because it is frozen.
pub(crate) struct Frozen;

fn edge_bounds(size: usize, requested: u64, front: bool) -> SliceBounds {
    let count = requested.min(size as u64) as usize;
    let start = if front { 0 } else { size.wrapping_sub(count) };
    SliceBounds { start, count }
}

impl ArrayStorage {
    /// Overwrites an existing element; false when `index` is past the end.
    pub(crate) fn replace_existing(&mut self, index: usize, value: Value) -> bool {
        if index >= self.size {
            return false;
        }
        unsafe { self.replace(index, value) };
        true
    }

    /// Swaps two existing elements; false when either is past the end.
    pub(crate) fn swap_existing(&mut self, left: usize, right: usize) -> bool {
        if left >= self.size || right >= self.size {
            return false;
        }
        if left != right {
            unsafe { self.swap(left, right) };
        }
        true
    }

    /// Stores `value` at `index`, filling any gap with nil.
    pub(crate) fn set(&mut self, index: usize, value: Value) {
        if index < self.size {
            unsafe { self.replace(index, value) };
            return;
        }
        if index > self.size {
            self.resize(index, Value::NIL);
        }
        self.push(value);
    }

    /// The element at a possibly negative index, or nil.
    pub(crate) fn at(&self, index: i64) -> Value {
        resolve_index(self.size, index).and_then(|index| self.get(index)).unwrap_or(Value::NIL)
    }

    pub(crate) fn resize(&mut self, size: usize, filler: Value) {
        self.reserve(size);
        let mut index = self.size;
        while index < size {
            unsafe { self.data.add(index).write(filler) };
            index = index.wrapping_add(1);
        }
        self.size = size;
    }

    /// Prepares Array#initialize's storage. A block fills it later.
    pub(crate) fn initialize(&mut self, length: usize, value: Value, by_block: bool) {
        if by_block {
            self.reserve(length);
        } else {
            self.size = 0;
            self.resize(length, value);
        }
    }

    /// Fills `length` elements from `start`, growing as needed. With
    /// `by_block`, only grows. False when the end would be too large.
    pub(crate) fn fill(&mut self, start: usize, length: i64, value: Value, by_block: bool) -> bool {
        if length < 0 {
            return true;
        }
        let Some(end) = start.checked_add(length as usize) else {
            return false;
        };
        if start >= MAX_CAPACITY || end > MAX_CAPACITY {
            return false;
        }
        if end > self.size {
            self.resize(end, Value::NIL);
        }
        if !by_block {
            let mut index = start;
            while index < end {
                unsafe { self.replace(index, value) };
                index = index.wrapping_add(1);
            }
        }
        true
    }

    /// Removes and returns the element at a possibly negative index, or nil
    /// when it's out of range. Freezing only blocks an in-range removal.
    pub(crate) fn take_at(&mut self, index: i64, frozen: bool) -> Result<Value, Frozen> {
        let Some(index) = resolve_index(self.size, index) else {
            return Ok(Value::NIL);
        };
        if frozen {
            return Err(Frozen);
        }
        let value = unsafe { self.get_unchecked(index) };
        self.erase(index, index.wrapping_add(1));
        Ok(value)
    }

    /// Replaces this storage's contents with `count` elements of `source`
    /// starting at `start`.
    fn copy_range_from(&mut self, source: &ArrayStorage, start: usize, count: usize) {
        let count = count.min(source.size.saturating_sub(start));
        self.reserve(count);
        if count != 0 {
            unsafe { memcpy(self.data.cast(), source.data.add(start).cast(), byte_len(count)) };
        }
        self.size = count;
    }

    /// Copies Array#first, #last, or #drop's portion into `destination`.
    pub(crate) fn copy_portion_to(&self, destination: &mut ArrayStorage, requested: u64, portion: u8) {
        let bounds = match portion {
            PORTION_FIRST => edge_bounds(self.size, requested, true),
            PORTION_LAST => edge_bounds(self.size, requested, false),
            PORTION_DROP => {
                let start = requested.min(self.size as u64) as usize;
                SliceBounds { start, count: self.size.wrapping_sub(start) }
            }
            _ => return,
        };
        if bounds.count != 0 {
            destination.copy_range_from(self, bounds.start, bounds.count);
        }
    }

    /// Moves up to `requested` elements from the front or back into
    /// `destination`. Freezing only blocks a nonempty removal.
    pub(crate) fn take_end_to(&mut self, destination: &mut ArrayStorage, requested: u64, front: bool, frozen: bool) -> Result<(), Frozen> {
        let bounds = edge_bounds(self.size, requested, front);
        if bounds.count == 0 {
            return Ok(());
        }
        if frozen {
            return Err(Frozen);
        }
        destination.copy_range_from(self, bounds.start, bounds.count);
        self.erase(bounds.start, bounds.start.wrapping_add(bounds.count));
        Ok(())
    }

    /// Appends up to `count` elements of `source` from `start`. A `None`
    /// source appends from this storage itself.
    pub(crate) fn append_from(&mut self, source: Option<&ArrayStorage>, start: usize, count: usize) {
        let source_size = source.map_or(self.size, |source| source.size);
        let count = count.min(source_size.saturating_sub(start));
        if count == 0 {
            return;
        }
        let size = self.size;
        let new_size = size.wrapping_add(count);
        self.grow(new_size);
        // Read our own data only after growing, which may move it. The source
        // range ends before the appended range starts.
        let source_data = source.map_or(self.data, |source| source.data);
        unsafe { memcpy(self.data.add(size).cast(), source_data.add(start).cast(), byte_len(count)) };
        self.size = new_size;
    }

    /// Appends `count` elements of `source` from `start`, padding with nil
    /// past its end. False when the result would be too large.
    pub(crate) fn append_padded_from(&mut self, source: Option<&ArrayStorage>, start: usize, count: usize) -> bool {
        let Some(size) = self.size.checked_add(count) else {
            return false;
        };
        if size > MAX_CAPACITY {
            return false;
        }
        self.grow(size);
        self.append_from(source, start, count);
        self.resize(size, Value::NIL);
        true
    }

    /// Fills this empty storage with `left` followed by `right`. False when
    /// the result would be too large.
    pub(crate) fn concat_from(&mut self, left: &ArrayStorage, right: &ArrayStorage) -> bool {
        let total = left.size.wrapping_add(right.size);
        if total > MAX_CAPACITY {
            return false;
        }
        self.reserve(total);
        self.append_from(Some(left), 0, left.size);
        self.append_from(Some(right), 0, right.size);
        true
    }

    /// Fills this empty storage with `times` copies of `source`. False when
    /// the result would be too large.
    pub(crate) fn repeat_from(&mut self, source: &ArrayStorage, times: u64) -> bool {
        let size = source.size;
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
        self.reserve(total);
        let data = self.data;
        unsafe { memcpy(data.cast(), source.data.cast(), byte_len(size)) };
        let mut filled = size;
        // Each copy can reuse the whole initialized prefix up to the remaining size.
        while filled < total {
            let count = filled.min(total.wrapping_sub(filled));
            unsafe { memcpy(data.add(filled).cast(), data.cast(), byte_len(count)) };
            filled = filled.wrapping_add(count);
        }
        self.size = total;
        true
    }

    pub(crate) fn copy_non_nil_to(&self, destination: &mut ArrayStorage) {
        let mut index = 0;
        while let Some(value) = self.get(index) {
            if !value.is_nil() {
                destination.push(value);
            }
            index = index.wrapping_add(1);
        }
    }

    /// Removes nils; true when any were removed.
    pub(crate) fn compact(&mut self) -> bool {
        let mut read = 0;
        let mut write = 0;
        while let Some(value) = self.get(read) {
            if !value.is_nil() {
                if write != read {
                    unsafe { self.replace(write, value) };
                }
                write = write.wrapping_add(1);
            }
            read = read.wrapping_add(1);
        }
        self.size = write;
        write != read
    }

    pub(crate) fn reverse_all(&mut self) {
        unsafe { self.reverse(0, self.size) };
    }

    pub(crate) fn rotate(&mut self, count: i64) {
        // Take the magnitude without signed overflow, including for i64::MIN.
        let Some(offset) = count.unsigned_abs().checked_rem(self.size as u64) else {
            return;
        };
        if offset != 0 {
            let offset = offset as usize;
            let split = if count < 0 { self.size.wrapping_sub(offset) } else { offset };
            unsafe {
                self.reverse(0, split);
                self.reverse(split, self.size);
                self.reverse(0, self.size);
            }
        }
    }

    /// Copies `source`'s elements over this storage's. A `None` source is
    /// this storage itself, which leaves it unchanged.
    pub(crate) fn replace_with(&mut self, source: Option<&ArrayStorage>) {
        if let Some(source) = source {
            self.copy_range_from(source, 0, source.size);
        }
    }

    /// Takes `source`'s buffer, leaving it empty. A `None` source is this
    /// storage itself, which leaves it unchanged.
    pub(crate) fn take_buffer_from(&mut self, source: Option<&mut ArrayStorage>) {
        let Some(source) = source else {
            return;
        };
        let previous = self.data;
        self.size = source.size;
        self.capacity = source.capacity;
        self.data = source.data;
        *source = ArrayStorage::empty();
        unsafe { free(previous.cast()) };
    }

    /// Copies the elements an ArithmeticSequence selects into
    /// `destination`.
    pub(crate) fn copy_sequence_to(
        &self,
        destination: &mut ArrayStorage,
        begin: Option<i64>,
        end: Option<i64>,
        step: i64,
        exclude_end: bool,
    ) -> SequenceSliceResult {
        copy_sequence(self, destination, begin, end, step, exclude_end)
    }

    /// Replaces `width` elements from `start` with the replacement.
    pub(crate) fn splice(&mut self, start: i64, width: i64, replacement: Replacement, frozen: bool) -> AssignmentResult {
        if width < 0 {
            return AssignmentResult::NegativeLength;
        }
        let Some(start) = assignment_start(self.size, start) else {
            return AssignmentResult::StartOutOfRange;
        };
        let scalar;
        let (source, count, aliases) = match replacement {
            Replacement::Value(value) => {
                scalar = value;
                (ptr::addr_of!(scalar), 1, false)
            }
            Replacement::Itself => (self.data.cast_const(), self.size, true),
            Replacement::Array(array) => (array.data.cast_const(), array.size, false),
        };
        unsafe { self.splice_words(start, width as u64, source, count, aliases, frozen) }
    }

    /// Inserts `count` values before `index`; a negative index counts the
    /// space after the last element.
    ///
    /// # Safety
    ///
    /// `values` points to `count` live values in a separate buffer.
    pub(crate) unsafe fn insert_values(&mut self, index: i64, values: *const Value, count: usize, frozen: bool) -> AssignmentResult {
        let start = if index < 0 {
            (self.size as i64).wrapping_add(1).wrapping_add(index)
        } else {
            index
        };
        if start < 0 {
            return AssignmentResult::StartOutOfRange;
        }
        unsafe { self.splice_words(start as usize, 0, values, count, false, frozen) }
    }

    // `source` holds `count` live values. With `aliases`, it points into this
    // storage.
    unsafe fn splice_words(
        &mut self,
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
        let size = self.size;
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

        self.grow(new_size);
        if tail != 0 && count != removed {
            let after_removed = start.wrapping_add(removed);
            unsafe {
                memmove(
                    self.data.add(after_replacement).cast(),
                    self.data.add(after_removed).cast(),
                    byte_len(tail),
                )
            };
        }
        let mut index = size;
        while index < start {
            unsafe { self.data.add(index).write(Value::NIL) };
            index = index.wrapping_add(1);
        }
        if count != 0 {
            unsafe { memcpy(self.data.add(start).cast(), source.cast(), byte_len(count)) };
        }
        self.size = new_size;
        if !snapshot.is_null() {
            unsafe { free(snapshot) };
        }
        AssignmentResult::Ok
    }

    /// Frees the buffer. The storage must not be used afterward.
    pub(crate) unsafe fn free_buffer(&mut self) {
        unsafe { free(self.data.cast()) };
    }

    /// # Safety
    ///
    /// The elements must stay live and unchanged during visitation. The
    /// visitor and outcome slots must be valid.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void, payload: *mut u64) -> Status {
        let mut index = 0;
        while index < self.size {
            let value = unsafe { self.data.add(index).read() };
            let status = unsafe { nat_rust_visit_value(visitor, value, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
            index = index.wrapping_add(1);
        }
        Status::Ok
    }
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
        destination.push(value);
        index = index.saturating_add(step);
    }
    SequenceSliceResult::Valid
}

/// # Safety
///
/// The storage must be live and exclusively accessible. When `source` points
/// inside it, its offset is kept across any allocation; otherwise it is a
/// separate buffer with `count` live values.
pub(crate) unsafe fn append_values(storage: *mut ArrayStorage, source: *const Value, count: usize) {
    if count == 0 {
        return;
    }
    let storage = unsafe { &mut *storage };
    let offset = source.addr().wrapping_sub(storage.data.addr());
    let size = storage.size;
    if offset < byte_len(size) {
        const VALUE_SHIFT: u32 = size_of::<Value>().trailing_zeros();
        storage.append_from(None, offset >> VALUE_SHIFT, count);
        return;
    }

    let new_size = size.wrapping_add(count);
    storage.grow(new_size);
    unsafe { memcpy(storage.data.add(size).cast(), source.cast(), byte_len(count)) };
    storage.size = new_size;
}
