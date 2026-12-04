use crate::{nat_rust_visit_value, Value};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::mem::size_of;

enum ArrayValues<const INLINE: usize> {
    Heap(Vec<Value>),
    Inline { len: usize, values: [Value; INLINE] },
}

#[repr(transparent)]
pub(crate) struct ArrayStorage<const INLINE: usize = 0> {
    values: ArrayValues<INLINE>,
}

pub(crate) const MAX_CAPACITY: usize = (isize::MAX as usize) / size_of::<Value>();

impl<const INLINE: usize> ArrayStorage<INLINE> {
    pub(crate) const fn empty() -> Self {
        let values = if INLINE == 0 { ArrayValues::Heap(Vec::new()) } else { ArrayValues::Inline { len: 0, values: [Value::NIL; INLINE] } };
        Self { values }
    }

    pub(crate) fn push(&mut self, value: Value) {
        self.extend_from_slice(core::slice::from_ref(&value));
    }

    pub(crate) fn len(&self) -> usize {
        match &self.values {
            ArrayValues::Heap(values) => values.len(),
            ArrayValues::Inline { len, .. } => *len,
        }
    }

    pub(crate) fn as_slice(&self) -> &[Value] {
        match &self.values {
            ArrayValues::Heap(values) => values,
            ArrayValues::Inline { len, values } => &values[..*len],
        }
    }

    fn as_mut_slice(&mut self) -> &mut [Value] {
        match &mut self.values {
            ArrayValues::Heap(values) => values,
            ArrayValues::Inline { len, values } => &mut values[..*len],
        }
    }

    pub(crate) fn data_pointer(&self) -> *const Value {
        self.as_slice().as_ptr()
    }

    pub(crate) fn truncate(&mut self, size: usize) {
        match &mut self.values {
            ArrayValues::Heap(values) => values.truncate(size),
            ArrayValues::Inline { len, .. } => *len = (*len).min(size),
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        self.as_slice().get(index).copied()
    }

    pub(crate) fn replace(&mut self, index: usize, value: Value) {
        self.as_mut_slice()[index] = value;
    }

    fn reserve(&mut self, capacity: usize) {
        if capacity > MAX_CAPACITY {
            crate::abort();
        }
        match &mut self.values {
            ArrayValues::Heap(values) => values.reserve(capacity.saturating_sub(values.len())),
            ArrayValues::Inline { len, values } if capacity > INLINE => {
                let mut heap = Vec::with_capacity(capacity.max(INLINE.wrapping_mul(2)));
                heap.extend_from_slice(&values[..*len]);
                self.values = ArrayValues::Heap(heap);
            }
            ArrayValues::Inline { .. } => {}
        }
    }

    pub(crate) fn grow(&mut self, required: usize) {
        self.reserve(required);
    }

    pub(crate) fn extend_from_slice(&mut self, source: &[Value]) {
        let end = self.len().wrapping_add(source.len());
        self.reserve(end);
        match &mut self.values {
            ArrayValues::Heap(values) => values.extend_from_slice(source),
            ArrayValues::Inline { len, values } => {
                values[*len..end].copy_from_slice(source);
                *len = end;
            }
        }
    }

    pub(crate) fn erase(&mut self, start: usize, end: usize) {
        let end = end.min(self.len());
        if start < end {
            match &mut self.values {
                ArrayValues::Heap(values) => {
                    values.drain(start..end);
                }
                ArrayValues::Inline { len, values } => {
                    values.copy_within(end..*len, start);
                    *len = len.wrapping_sub(end.wrapping_sub(start));
                }
            }
        }
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(Value) -> bool) {
        match &mut self.values {
            ArrayValues::Heap(values) => values.retain(|&value| keep(value)),
            ArrayValues::Inline { len, values } => {
                let mut write = 0usize;
                for read in 0..*len {
                    let value = values[read];
                    if keep(value) {
                        values[write] = value;
                        write = write.wrapping_add(1);
                    }
                }
                *len = write;
            }
        }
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

pub(crate) fn slice_bounds(size: usize, start: i64, end: i64, end_kind: u8, remove: bool) -> Result<SliceBounds, SliceResult> {
    let start = if start == size as i64 { size } else { resolve_index(size, start).ok_or(SliceResult::Invalid)? };
    let length = match end_kind {
        SLICE_LENGTH => {
            if end < 0 {
                return Err(SliceResult::Invalid);
            }
            end
        }
        SLICE_INCLUSIVE | SLICE_EXCLUSIVE => range_width(size, start as i64, end, end_kind == SLICE_INCLUSIVE),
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
pub(crate) enum Replacement<'a, const INLINE: usize> {
    Value(Value),
    /// The receiver's own elements, as read before the splice.
    Itself,
    Array(&'a ArrayStorage<INLINE>),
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

impl<const INLINE: usize> ArrayStorage<INLINE> {
    /// Overwrites an existing element; false when `index` is past the end.
    pub(crate) fn replace_existing(&mut self, index: usize, value: Value) -> bool {
        match self.as_mut_slice().get_mut(index) {
            Some(slot) => {
                *slot = value;
                true
            }
            None => false,
        }
    }

    /// Swaps two existing elements; false when either is past the end.
    pub(crate) fn swap_existing(&mut self, left: usize, right: usize) -> bool {
        if left >= self.len() || right >= self.len() {
            return false;
        }
        self.as_mut_slice().swap(left, right);
        true
    }

    /// Stores `value` at `index`, filling any gap with nil.
    pub(crate) fn set(&mut self, index: usize, value: Value) {
        if index >= self.len() {
            self.resize(index.wrapping_add(1), Value::NIL);
        }
        self.replace(index, value);
    }

    /// The element at a possibly negative index, or nil.
    pub(crate) fn at(&self, index: i64) -> Value {
        resolve_index(self.len(), index).and_then(|index| self.get(index)).unwrap_or(Value::NIL)
    }

    pub(crate) fn resize(&mut self, size: usize, filler: Value) {
        self.reserve(size);
        match &mut self.values {
            ArrayValues::Heap(values) => values.resize(size, filler),
            ArrayValues::Inline { len, values } => {
                if size > *len {
                    values[*len..size].fill(filler);
                }
                *len = size;
            }
        }
    }

    /// Prepares Array#initialize's storage. A block fills it later.
    pub(crate) fn initialize(&mut self, length: usize, value: Value, by_block: bool) {
        if by_block {
            self.reserve(length);
        } else {
            self.truncate(0);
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
        if end > self.len() {
            self.resize(end, Value::NIL);
        }
        if !by_block {
            self.as_mut_slice()[start..end].fill(value);
        }
        true
    }

    /// Removes and returns the element at a possibly negative index, or nil
    /// when it's out of range. Freezing only blocks an in-range removal.
    pub(crate) fn take_at(&mut self, index: i64, frozen: bool) -> Result<Value, Frozen> {
        let Some(index) = resolve_index(self.len(), index) else {
            return Ok(Value::NIL);
        };
        if frozen {
            return Err(Frozen);
        }
        let value = self.as_slice()[index];
        self.erase(index, index.wrapping_add(1));
        Ok(value)
    }

    /// Replaces this storage's contents with `count` elements of `source`
    /// starting at `start`.
    fn copy_range_from(&mut self, source: &ArrayStorage<INLINE>, start: usize, count: usize) {
        let start = start.min(source.len());
        let count = count.min(source.len().wrapping_sub(start));
        self.truncate(0);
        self.extend_from_slice(&source.as_slice()[start..start.wrapping_add(count)]);
    }

    /// Copies Array#first, #last, or #drop's portion into `destination`.
    pub(crate) fn copy_portion_to(&self, destination: &mut ArrayStorage<INLINE>, requested: u64, portion: u8) {
        let bounds = match portion {
            PORTION_FIRST => edge_bounds(self.len(), requested, true),
            PORTION_LAST => edge_bounds(self.len(), requested, false),
            PORTION_DROP => {
                let start = requested.min(self.len() as u64) as usize;
                SliceBounds { start, count: self.len().wrapping_sub(start) }
            }
            _ => return,
        };
        if bounds.count != 0 {
            destination.copy_range_from(self, bounds.start, bounds.count);
        }
    }

    /// Moves up to `requested` elements from the front or back into
    /// `destination`. Freezing only blocks a nonempty removal.
    pub(crate) fn take_end_to(
        &mut self,
        destination: &mut ArrayStorage<INLINE>,
        requested: u64,
        front: bool,
        frozen: bool,
    ) -> Result<(), Frozen> {
        let bounds = edge_bounds(self.len(), requested, front);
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
    pub(crate) fn append_from(&mut self, source: Option<&ArrayStorage<INLINE>>, start: usize, count: usize) {
        let source_size = source.map_or(self.len(), ArrayStorage::len);
        let count = count.min(source_size.saturating_sub(start));
        if count == 0 {
            return;
        }
        self.reserve(self.len().wrapping_add(count));
        let range = start..start.wrapping_add(count);
        match source {
            Some(source) => self.extend_from_slice(&source.as_slice()[range]),
            None => match &mut self.values {
                ArrayValues::Heap(values) => values.extend_from_within(range),
                ArrayValues::Inline { len, values } => {
                    values.copy_within(range, *len);
                    *len = len.wrapping_add(count);
                }
            },
        }
    }

    /// Appends `count` elements of `source` from `start`, padding with nil
    /// past its end. False when the result would be too large.
    pub(crate) fn append_padded_from(&mut self, source: Option<&ArrayStorage<INLINE>>, start: usize, count: usize) -> bool {
        let Some(size) = self.len().checked_add(count) else {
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
    pub(crate) fn concat_from(&mut self, left: &ArrayStorage<INLINE>, right: &ArrayStorage<INLINE>) -> bool {
        let total = left.len().wrapping_add(right.len());
        if total > MAX_CAPACITY {
            return false;
        }
        self.reserve(total);
        self.extend_from_slice(left.as_slice());
        self.extend_from_slice(right.as_slice());
        true
    }

    /// Fills this empty storage with `times` copies of `source`. False when
    /// the result would be too large.
    pub(crate) fn repeat_from(&mut self, source: &ArrayStorage<INLINE>, times: u64) -> bool {
        let Some(total) = (source.len() as u64).checked_mul(times) else {
            return false;
        };
        if total > MAX_CAPACITY as u64 {
            return false;
        }
        self.reserve(total as usize);
        let mut copy = 0;
        while copy < times && !source.as_slice().is_empty() {
            self.extend_from_slice(source.as_slice());
            copy = copy.wrapping_add(1);
        }
        true
    }

    pub(crate) fn copy_non_nil_to(&self, destination: &mut ArrayStorage<INLINE>) {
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
        let before = self.len();
        self.retain(|value| !value.is_nil());
        self.len() != before
    }

    pub(crate) fn reverse_all(&mut self) {
        self.as_mut_slice().reverse();
    }

    pub(crate) fn rotate(&mut self, count: i64) {
        // Take the magnitude without signed overflow, including for i64::MIN.
        let Some(offset) = count.unsigned_abs().checked_rem(self.len() as u64) else {
            return;
        };
        let offset = offset as usize;
        if count < 0 {
            self.as_mut_slice().rotate_right(offset);
        } else {
            self.as_mut_slice().rotate_left(offset);
        }
    }

    /// Copies `source`'s elements over this storage's. A `None` source is
    /// this storage itself, which leaves it unchanged.
    pub(crate) fn replace_with(&mut self, source: Option<&ArrayStorage<INLINE>>) {
        if let Some(source) = source {
            self.copy_range_from(source, 0, source.len());
        }
    }

    /// Takes `source`'s buffer, leaving it empty. A `None` source is this
    /// storage itself, which leaves it unchanged.
    pub(crate) fn take_buffer_from(&mut self, source: Option<&mut ArrayStorage<INLINE>>) {
        let Some(source) = source else {
            return;
        };
        *self = core::mem::replace(source, Self::empty());
    }

    /// Copies the elements an ArithmeticSequence selects into
    /// `destination`.
    pub(crate) fn copy_sequence_to(
        &self,
        destination: &mut ArrayStorage<INLINE>,
        begin: Option<i64>,
        end: Option<i64>,
        step: i64,
        exclude_end: bool,
    ) -> SequenceSliceResult {
        copy_sequence(self, destination, begin, end, step, exclude_end)
    }

    /// Replaces `width` elements from `start` with the replacement.
    pub(crate) fn splice(&mut self, start: i64, width: i64, replacement: Replacement<INLINE>, frozen: bool) -> AssignmentResult {
        if width < 0 {
            return AssignmentResult::NegativeLength;
        }
        let Some(start) = assignment_start(self.len(), start) else {
            return AssignmentResult::StartOutOfRange;
        };
        match replacement {
            Replacement::Value(value) => self.splice_values(start, width as u64, &[value], frozen),
            Replacement::Itself => {
                let copy = self.as_slice().to_vec();
                self.splice_values(start, width as u64, &copy, frozen)
            }
            Replacement::Array(array) => self.splice_values(start, width as u64, array.as_slice(), frozen),
        }
    }

    /// Inserts `values` before `index`; a negative index counts the space
    /// after the last element.
    pub(crate) fn insert_slice(&mut self, index: i64, values: &[Value], frozen: bool) -> AssignmentResult {
        let start = if index < 0 { (self.len() as i64).wrapping_add(1).wrapping_add(index) } else { index };
        if start < 0 {
            return AssignmentResult::StartOutOfRange;
        }
        self.splice_values(start as usize, 0, values, frozen)
    }

    /// Inserts `count` values before `index`; a negative index counts the
    /// space after the last element.
    ///
    /// # Safety
    ///
    /// `values` points to `count` live values in a separate buffer.
    pub(crate) unsafe fn insert_values(&mut self, index: i64, values: *const Value, count: usize, frozen: bool) -> AssignmentResult {
        let values = if count == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(values, count) } };
        self.insert_slice(index, values, frozen)
    }

    fn splice_values(&mut self, start: usize, width: u64, replacement: &[Value], frozen: bool) -> AssignmentResult {
        if start >= MAX_CAPACITY {
            return AssignmentResult::IndexTooLarge;
        }
        let size = self.len();
        let remaining = size.saturating_sub(start);
        let removed = width.min(remaining as u64) as usize;
        let tail = remaining.wrapping_sub(removed);
        if replacement.len() > MAX_CAPACITY {
            return AssignmentResult::ArrayTooLarge;
        }
        // Each summand is now bounded by MAX_CAPACITY, below usize::MAX / 3.
        let new_size = start.wrapping_add(replacement.len()).wrapping_add(tail);
        if new_size > MAX_CAPACITY {
            return AssignmentResult::ArrayTooLarge;
        }
        if frozen {
            return AssignmentResult::Frozen;
        }
        self.reserve(new_size);
        match &mut self.values {
            ArrayValues::Heap(values) => {
                if start > size {
                    values.resize(start, Value::NIL);
                }
                values.splice(start..start.wrapping_add(removed), replacement.iter().copied());
            }
            ArrayValues::Inline { len, values } => {
                let end = start.wrapping_add(replacement.len());
                if start > size {
                    values[size..start].fill(Value::NIL);
                } else {
                    values.copy_within(start.wrapping_add(removed)..size, end);
                }
                values[start..end].copy_from_slice(replacement);
                *len = new_size;
            }
        }
        AssignmentResult::Ok
    }

    /// Frees the buffer, leaving the storage empty.
    pub(crate) fn free_buffer(&mut self) {
        *self = Self::empty();
    }

    /// # Safety
    ///
    /// The elements must stay live and unchanged during visitation. The
    /// visitor and outcome slots must be valid.
    pub(crate) unsafe fn trace(&self, visitor: *mut c_void) {
        for &value in self.as_slice() {
            unsafe { nat_rust_visit_value(visitor, value) };
        }
    }
}

fn copy_sequence<const INLINE: usize>(
    source: &ArrayStorage<INLINE>,
    destination: &mut ArrayStorage<INLINE>,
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
        return if strided { SequenceSliceResult::OutOfRange } else { SequenceSliceResult::Invalid };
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
        destination.push(source.as_slice()[index as usize]);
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
    let offset = source.addr().wrapping_sub(storage.data_pointer().addr());
    if offset < storage.len().wrapping_mul(size_of::<Value>()) {
        storage.append_from(None, offset / size_of::<Value>(), count);
        return;
    }
    storage.reserve(storage.len().wrapping_add(count));
    storage.extend_from_slice(unsafe { core::slice::from_raw_parts(source, count) });
}
