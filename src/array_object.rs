use crate::args::{Args, ArgsSource, nat_rust_argument_value};
use crate::array_storage::{range_width, resolve_index, ArrayStorage, MAX_CAPACITY};
use crate::bsearch;
use crate::object::Gc;
use crate::env::ExceptionScope;
use crate::value::{call_optional_conversion, conversion_error, ConversionError};
use crate::{
    append_hash, box_hash, compare_elements, elements_equal, hash_as_i64, nat_rust_string_append_parts,
    nat_rust_string_create, read_outcome, read_value_outcome, value_hash, with_comparison,
    with_hashing, with_inspection, with_joining, write_outcome, write_value_outcome,
    Block, Comparison, RecursionFrame, RubyExit, RubyResult, Status, Value,
    ORDERED_HASH_SEED,
};
use core::ffi::{c_void, CStr};

const SMALL_ARRAY_LEN: usize = 16;

fn flatten_child(block: &Block, item: Value) -> RubyResult<Option<ArrayHandle>> {
    let array = try_convert_array(block.env, item)?;
    Ok(ArrayHandle::from_value(array))
}

// The path holds the arrays on the current descent so recursion is caught.
fn mark_flatten_path(
    block: &Block,
    path: *mut c_void,
    array: &ArrayHandle,
    enter: bool,
) -> RubyResult<bool> {
    let path = unsafe { &*path.cast::<ArrayHandle>() };
    let owner = array.value().to_bits();
    let mut index = path.len();
    while index > 0 {
        index = index.wrapping_sub(1);
        if path.get(index).map(|value| value.to_bits()) == Some(owner) {
            if enter {
                return Ok(false);
            }
            path.erase(index, index.wrapping_add(1));
            return Ok(true);
        }
    }
    if enter {
        path.store(block, path.len(), Value::from_bits(owner))?;
    }
    Ok(true)
}

fn push_flatten_frame(
    block: &Block,
    stack: &ArrayHandle,
    array: &ArrayHandle,
    next: usize,
) -> RubyResult<()> {
    stack.store(block, stack.len(), array.value())?;
    stack.store(block, stack.len(), Value::from_nonnegative_fixnum(next))
}

fn flatten(
    source: &ArrayHandle,
    result: &ArrayHandle,
    stack: &ArrayHandle,
    path: *mut c_void,
    depth: i32,
    block: &Block,
) -> RubyResult<u64> {
    let mut index = 0;
    let mut current = loop {
        let Some(item) = source.get(index) else {
            return Ok(0);
        };
        if let Some(child) = flatten_child(block, item)? {
            break child;
        }
        index = index.wrapping_add(1);
    };

    // A coercion can change earlier slots or shorten the receiver. Take its
    // live prefix only once we know that some element needs flattening.
    let prefix = index.min(source.len());
    if prefix != 0 {
        append_padded(block.env, source, result, 0, prefix)?;
    }
    if depth < 0 {
        mark_flatten_path(block, path, source, true)?;
        mark_flatten_path(block, path, &current, true)?;
    }
    push_flatten_frame(block, stack, source, prefix.wrapping_add(1))?;
    index = 0;

    loop {
        while let Some(item) = current.get(index) {
            index = index.wrapping_add(1);
            let child = if depth < 0 || (stack.len() >> 1) < depth as usize {
                flatten_child(block, item)?
            } else {
                None
            };
            if let Some(child) = child {
                if depth < 0 && !mark_flatten_path(block, path, &child, true)? {
                    let mut payload = 0;
                    let status = unsafe {
                        array_flatten_recursive_error(
                            block.env, &mut payload,
                        )
                    };
                    return read_outcome(status, payload);
                }
                push_flatten_frame(block, stack, &current, index)?;
                current = child;
                index = 0;
            } else {
                result.store(block, result.len(), item)?;
            }
        }

        let length = stack.len();
        let Some(parent_slot) = length.checked_sub(2) else {
            return Ok(1);
        };
        if depth < 0 {
            mark_flatten_path(block, path, &current, false)?;
        }
        let Some(parent) = stack.get(parent_slot).and_then(ArrayHandle::from_value) else {
            return Ok(1);
        };
        index = stack.get(parent_slot.wrapping_add(1)).and_then(Value::as_fixnum).unwrap_or(0) as usize;
        current = parent;
        stack.erase_range(block, parent_slot, length)?;
    }
}

fn contains_eql(array: &ArrayHandle, block: &Block, item: Value) -> RubyResult<bool> {
    let mut index = 0;
    while let Some(candidate) = array.get(index) {
        if elements_equal(block.env, item, candidate, Comparison::Eql)? {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

fn stage_operand(
    staged: &ArrayHandle,
    args: *const c_void,
    index: usize,
    block: &Block,
) -> RubyResult<usize> {
    let operand = unsafe { nat_rust_argument_value(args, index) };
    let source = crate::value::coerce_value(block.env, operand, crate::value::ValueConversion::Array)?;
    let _lock = crate::gc::GcLock::new();
    staged.push(source);
    Ok(array_of(block.env, source)?.len())
}

fn product_size_error(block: &Block) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe {
        array_product_size_error(block.env, &mut payload)
    };
    read_value_outcome(status, payload)
}

fn product(receiver: Value, args: *const c_void, count: usize, block: &mut Block) -> RubyResult<Value> {
    let (operands, operand_array) = ArrayHandle::create(count.wrapping_add(1))?;
    // The collector recognizes object pointers, including values on the
    // argument stack. Optimized code can keep only an Array's storage pointer.
    let _operand_root = unsafe { Args::push(&ArgsSource::tagged(&[operand_array]), 1, false) }?;
    operands.store(block, 0, receiver)?;
    let mut index = 0;
    while index < count {
        stage_operand(&operands, args, index, block)?;
        index = index.wrapping_add(1);
    }

    let width = operands.len();
    let mut combinations = 1usize;
    index = 0;
    while index < width {
        let Some(operand) = operands.get(index).and_then(ArrayHandle::from_value) else {
            return product_size_error(block);
        };
        let Some(size) = combinations.checked_mul(operand.len()) else {
            return product_size_error(block);
        };
        combinations = size;
        if combinations == 0 {
            break;
        }
        index = index.wrapping_add(1);
    }
    if combinations > MAX_CAPACITY {
        return product_size_error(block);
    }

    let (rows, result) = ArrayHandle::create(combinations)?;
    let _rows_root = unsafe { Args::push(&ArgsSource::tagged(&[result]), 1, false) }?;
    let mut iteration = 0;
    while iteration < combinations {
        let (row, row_value) = ArrayHandle::create(width)?;
        let mut remaining = iteration;
        let mut stride = combinations;
        let mut column = 0;
        while column < width {
            let Some(operand) = operands.get(column).and_then(ArrayHandle::from_value) else {
                return product_size_error(block);
            };
            let Some(next_stride) = stride.checked_div(operand.len()) else {
                return product_size_error(block);
            };
            stride = next_stride;
            let Some(index) = remaining.checked_div(stride) else {
                return product_size_error(block);
            };
            let Some(value) = operand.get(index) else {
                return product_size_error(block);
            };
            row.store(block, column, value)?;
            remaining = remaining.wrapping_sub(index.wrapping_mul(stride));
            column = column.wrapping_add(1);
        }
        rows.store(block, iteration, row_value)?;
        iteration = iteration.wrapping_add(1);
    }
    if block.block.is_null() {
        return Ok(result);
    }
    each(&rows, block)?;
    Ok(receiver)
}

fn append_union_operand(
    operand: &ArrayHandle,
    result: Option<&ArrayHandle>,
    block: &mut Block,
    hash: *mut c_void,
) -> RubyResult<()> {
    let Some(result) = result else {
        collect_unique(operand, block, hash)?;
        return Ok(());
    };

    let mut index = 0;
    while let Some(item) = operand.get(index) {
        if !contains_eql(result, block, item)? {
            result.store(block, result.len(), item)?;
        }
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn union(
    receiver: &ArrayHandle,
    other: Option<&ArrayHandle>,
    staged: Option<&ArrayHandle>,
    args: *const c_void,
    count: usize,
    block: &mut Block,
) -> RubyResult<Value> {
    let mut total = receiver.len();
    if let Some(other) = other {
        total = total.saturating_add(other.len());
    }
    if let Some(staged) = staged {
        let mut index = 0;
        while index < count {
            total = total.saturating_add(stage_operand(staged, args, index, block)?);
            index = index.wrapping_add(1);
        }
    }

    let small = total <= SMALL_ARRAY_LEN;
    let (result, owner) = if small {
        let (result, owner) = ArrayHandle::create(10)?;
        (Some(result), owner)
    } else {
        (None, crate::hash_object::create_hash()?)
    };
    let hash = if small { core::ptr::null_mut() } else { owner.to_bits() as *mut c_void };
    append_union_operand(receiver, result.as_ref(), block, hash)?;
    if let Some(other) = other {
        append_union_operand(other, result.as_ref(), block, hash)?;
    }
    if let Some(staged) = staged {
        let mut index = 0;
        while let Some(operand) = staged.get(index).and_then(ArrayHandle::from_value) {
            append_union_operand(&operand, result.as_ref(), block, hash)?;
            index = index.wrapping_add(1);
        }
    }

    if small {
        return Ok(owner);
    }
    crate::hash_object::entries_method(block.env, Value::from_bits(hash as u64), false)
}

fn build_set(array: &ArrayHandle, block: &mut Block) -> RubyResult<Value> {
    let hash = crate::hash_object::create_hash()?;
    collect_unique(array, block, hash.to_bits() as *mut c_void)?;
    Ok(hash)
}

fn lookup_set(hash: Value, block: &Block, item: Value, remove: bool) -> RubyResult<bool> {
    crate::hash_object::lookup_key(block.env, hash, item, remove)
}

fn excluded_by_operands(staged: &ArrayHandle, block: &Block, item: Value) -> RubyResult<bool> {
    let mut index = 0;
    while let Some(operand) = staged.get(index) {
        let found = if let Some(array) = ArrayHandle::from_value(operand) {
            contains_eql(&array, block, item)?
        } else {
            lookup_set(operand, block, item, false)?
        };
        if found {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

fn difference(
    receiver: &ArrayHandle,
    other: Option<&ArrayHandle>,
    staged: Option<&ArrayHandle>,
    args: *const c_void,
    count: usize,
    block: &mut Block,
) -> RubyResult<Value> {
    let (result, owner) = ArrayHandle::create(10)?;
    let large_receiver = receiver.len() > SMALL_ARRAY_LEN;
    let mut other_hash = None;
    if let Some(other) = other {
        if large_receiver && other.len() > SMALL_ARRAY_LEN {
            other_hash = Some(build_set(other, block)?);
        }
    }
    if let Some(staged) = staged {
        let mut index = 0;
        while index < count {
            let length = stage_operand(staged, args, index, block)?;
            if large_receiver && length > SMALL_ARRAY_LEN {
                if let Some(array) = staged.get(index).and_then(ArrayHandle::from_value) {
                    let hash = build_set(&array, block)?;
                    staged.store(block, index, hash)?;
                }
            }
            index = index.wrapping_add(1);
        }
    }

    let mut index = 0;
    while let Some(item) = receiver.get(index) {
        let excluded = if let Some(hash) = other_hash {
            lookup_set(hash, block, item, false)?
        } else if let Some(other) = other {
            contains_eql(other, block, item)?
        } else if let Some(staged) = staged {
            excluded_by_operands(staged, block, item)?
        } else {
            false
        };
        if !excluded {
            // Binary subtraction reads the slot again after a hash lookup.
            let item = if other_hash.is_some() {
                receiver.get(index).unwrap_or(Value::NIL)
            } else {
                item
            };
            result.store(block, result.len(), item)?;
        }
        index = index.wrapping_add(1);
    }
    Ok(owner)
}

fn intersection_pair(
    left: &ArrayHandle,
    right: &ArrayHandle,
    block: &mut Block,
) -> RubyResult<(ArrayHandle, Value)> {
    let (result, owner) = ArrayHandle::create(10)?;
    if left.len() == 0 || right.len() == 0 {
        return Ok((result, owner));
    }

    let hash = if left.len() > SMALL_ARRAY_LEN || right.len() > SMALL_ARRAY_LEN {
        Some(build_set(right, block)?)
    } else {
        None
    };
    let mut index = 0;
    while let Some(item) = left.get(index) {
        let common = if let Some(hash) = hash {
            // A matching key is removed so it cannot contribute twice.
            lookup_set(hash, block, item, true)?
        } else {
            contains_eql(right, block, item)? && !contains_eql(&result, block, item)?
        };
        if common {
            result.store(block, result.len(), item)?;
        }
        index = index.wrapping_add(1);
    }
    Ok((result, owner))
}

fn intersection(
    receiver: &ArrayHandle,
    other: Option<&ArrayHandle>,
    args: *const c_void,
    count: usize,
    block: &mut Block,
) -> RubyResult<Value> {
    if let Some(other) = other {
        return intersection_pair(receiver, other, block).map(|(_, owner)| owner);
    }

    let mut left = receiver;
    let mut intermediate;
    let mut owner = Value::NIL;
    let mut index = 0;
    while index < count {
        let operand = unsafe { nat_rust_argument_value(args, index) };
        let right = array_of(block.env, crate::value::coerce_value(block.env, operand, crate::value::ValueConversion::Array)?)?;
        (intermediate, owner) = intersection_pair(left, &right, block)?;
        left = &intermediate;
        index = index.wrapping_add(1);
    }
    Ok(owner)
}

fn intersects(left: &ArrayHandle, right: &ArrayHandle, block: &mut Block) -> RubyResult<bool> {
    let left_len = left.len();
    let right_len = right.len();
    if left_len == 0 || right_len == 0 {
        return Ok(false);
    }

    let (scan, hash) = if left_len <= SMALL_ARRAY_LEN && right_len <= SMALL_ARRAY_LEN {
        (left, None)
    } else if left_len <= right_len {
        (right, Some(build_set(left, block)?))
    } else {
        (left, Some(build_set(right, block)?))
    };

    let mut index = 0;
    while let Some(item) = scan.get(index) {
        let found = if let Some(hash) = hash {
            lookup_set(hash, block, item, false)?
        } else {
            contains_eql(right, block, item)?
        };
        if found {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

fn collect_unique(array: &ArrayHandle, block: &mut Block, hash: *mut c_void) -> RubyResult<usize> {
    let has_block = !block.block.is_null();
    let mut index = 0;
    let mut count = 0usize;
    while let Some(item) = array.get(index) {
        let key = if has_block { block.run(&[item])? } else { item };
        let inserted = crate::hash_object::put_if_absent(block.env, Value::from_bits(hash as u64), key, item)?;
        count = count.wrapping_add(usize::from(inserted));
        index = index.wrapping_add(1);
    }
    Ok(count)
}

fn initialize(
    array: &ArrayHandle,
    block: &mut Block,
    size: Option<Value>,
    default: Option<Value>,
) -> RubyResult<u64> {
    let mut payload = 0;
    let mut length = 0;
    if let Some(size) = size {
        length = if let Some(integer) = size.as_fixnum() {
            integer
        } else {
            if default.is_none() {
                let source = try_convert_array(block.env, size)?;
                if let Some(source) = ArrayHandle::from_value(source) {
                    array.assert_mutable(block.env)?;
                    array.replace_with(source);
                    return Ok(0);
                }
            }
            crate::integer_methods::integer_to_i64(block.env, size)?
        };
        if length < 0 || length as usize > MAX_CAPACITY {
            let status = unsafe {
                array_initialize_size_error(block.env, length < 0, &mut payload)
            };
            return read_outcome(status, payload);
        }
    }

    let has_block = !block.block.is_null();
    array.assert_mutable(block.env)?;
    array.initialize_storage(length as usize, default.unwrap_or(Value::NIL), has_block && size.is_some());
    if !has_block {
        return Ok(0);
    }
    if size.is_none() {
        let status = unsafe {
            nat_rust_array_warn_unused_initialize_block(block.env, &mut payload)
        };
        return read_outcome(status, payload);
    }
    if default.is_some() {
        block.warn_overrides_default()?;
    }

    let mut index = 0;
    while index < length as usize {
        let value = block.run(&[Value::from_nonnegative_fixnum(index)])?;
        array.assert_mutable(block.env)?;
        let _lock = crate::gc::GcLock::new();
        array.set(index, value);
        array.resize(index.wrapping_add(1), Value::NIL);
        index = index.wrapping_add(1);
    }
    Ok(0)
}

#[derive(Default)]
pub(crate) struct ArrayOperand {
    start: i64,
    end: i64,
    is_range: bool,
    exclude_end: bool,
}

// An index argument, or with `allow_range` a Range or anything that answers
// begin, end, and exclude_end?. Missing range ends mean the whole array.
fn array_operand(env: *mut c_void, operand: Value, allow_range: bool) -> RubyResult<ArrayOperand> {
    if allow_range {
        if let Some((begin, end, exclude_end)) = range_components(env, operand)? {
            let start = if begin.is_nil() { 0 } else { crate::integer_methods::integer_to_i64(env, begin)? };
            let stop = if end.is_nil() { -1 } else { crate::integer_methods::integer_to_i64(env, end)? };
            return Ok(ArrayOperand { start, end: stop, is_range: true, exclude_end: !end.is_nil() && exclude_end });
        }
    }
    let start = crate::integer_methods::integer_to_i64(env, operand)?;
    Ok(ArrayOperand { start, ..ArrayOperand::default() })
}

fn range_components(env: *mut c_void, operand: Value) -> RubyResult<Option<(Value, Value, bool)>> {
    if let Some(endpoints) = crate::range_object::range_endpoints(operand) {
        return Ok(Some(endpoints));
    }
    let kind = crate::object::type_of(operand);
    if operand.as_fixnum().is_some() || kind == crate::object::ARITHMETIC_SEQUENCE {
        return Ok(None);
    }
    let respond = |name| crate::responds_to(env, operand, name);
    if !respond(c"begin")? {
        return Ok(None);
    }
    let begin = crate::send_with_arguments(env, operand, c"begin", &[])?;
    if !respond(c"end")? {
        return Ok(None);
    }
    let end = crate::send_with_arguments(env, operand, c"end", &[])?;
    if !respond(c"exclude_end?")? {
        return Ok(None);
    }
    let exclude_end = crate::send_with_arguments(env, operand, c"exclude_end?", &[])?.is_truthy();
    Ok(Some((begin, end, exclude_end)))
}

// Appends `count` elements of `source` from `start`, padding with nil past
// its end.
fn append_padded(
    env: *mut c_void, source: &ArrayHandle, destination: &ArrayHandle, start: usize, count: usize, ) -> RubyResult<()> {
    let appended = destination.append_padded_from(*source, start, count);
    if !appended {
        let index = destination.len().wrapping_add(count).wrapping_sub(1);
        use crate::errors::{raise, Part};
        return raise(env, c"IndexError", &[Part::Text(b"index "), Part::Unsigned(index as u64), Part::Text(b" too big")]);
    }
    Ok(())
}

fn array_values_at(env: *mut c_void, source: &ArrayHandle, destination: &ArrayHandle, args: *const c_void, count: usize) -> RubyResult<u64> {
    let original_len = source.len();
    let result = (|| {
        let mut index = 0;
        let mut payload = 0;
        while index < count {
            let operand = array_operand(env, unsafe { nat_rust_argument_value(args, index) }, true)?;
            let (start, width) = if operand.is_range {
                let mut start = operand.start;
                if start < 0 {
                    start = start.wrapping_add(original_len as i64);
                }
                if start < 0 {
                    let status = unsafe {
                        array_values_range_error(env, args, index, &mut payload)
                    };
                    return read_outcome(status, payload);
                }
                let width = range_width(original_len, start, operand.end, !operand.exclude_end);
                (start as usize, width as usize)
            } else {
                let len = source.len();
                (resolve_index(len, operand.start).unwrap_or(len), 1)
            };
            if width != 0 {
                append_padded(env, source, destination, start, width)?;
            }
            index = index.wrapping_add(1);
        }
        Ok(0)
    })();
    result
}

fn fill(
    array: &ArrayHandle,
    block: &mut Block,
    value: Value,
    start_arg: Value,
    length_arg: Value,
    allow_range: bool,
) -> RubyResult<u64> {
    let original_len = array.len();
    let mut payload = 0;
    let mut operand = ArrayOperand::default();
    if !start_arg.is_nil() {
        operand = array_operand(block.env, start_arg, allow_range)?;
    }

    let mut start = operand.start;
    let length = if operand.is_range {
        if start < 0 {
            start = start.wrapping_add(original_len as i64);
        }
        if start < 0 {
            let status = unsafe {
                array_fill_range_error(block.env, start_arg, &mut payload)
            };
            return read_outcome(status, payload);
        }
        range_width(original_len, start, operand.end, !operand.exclude_end)
    } else {
        let size = array.len() as i64;
        if start < 0 {
            start = start.wrapping_add(size).max(0);
        }
        if length_arg.is_nil() {
            size.wrapping_sub(start)
        } else {
            crate::integer_methods::integer_to_i64(block.env, length_arg)?
        }
    };

    let by_block = !block.block.is_null();
    array.assert_mutable(block.env)?;
    let filled = array.fill_storage(start as usize, length, value, by_block);
    if !filled {
        return crate::errors::raise(block.env, c"ArgumentError", &[crate::errors::Part::Text(b"argument too big")]);
    }
    if by_block && length > 0 {
        let end = start.wrapping_add(length) as usize;
        let mut index = start as usize;
        while index < end {
            let replacement = block.run(&[Value::from_nonnegative_fixnum(index)])?;
            // Ruby 4.0.9 checks the frozen flag before the fill loop. A
            // callback can shrink the array, which stops the fill here.
            let stored = {
                let _lock = crate::gc::GcLock::new();
                index < array.len() && array.fill_storage(index, 1, replacement, false)
            };
            if !stored {
                break;
            }
            index = index.wrapping_add(1);
        }
    }
    Ok(0)
}

fn concat(
    env: *mut c_void,
    receiver: *mut c_void,
    destination: *mut c_void,
    args: *const c_void,
    count: usize,
    ) -> RubyResult<u64> {
    let mut index = 0;
    while index < count {
        let operand = unsafe { nat_rust_argument_value(args, index) };
        let source = crate::value::coerce_value(env, operand, crate::value::ValueConversion::Array)?;
        append_array(env, Value::from_bits(destination as u64), source)?;
        index = index.wrapping_add(1);
    }

    if !core::ptr::eq(receiver, destination) {
        append_array(env, Value::from_bits(receiver as u64), Value::from_bits(destination as u64))?;
    }
    Ok(0)
}

// Appends the elements of `source` to `target`, raising if `target` is
// frozen and there's anything to append.
fn append_array(env: *mut c_void, target: Value, source: Value) -> RubyResult<()> {
    let source = array_of(env, source)?;
    if source.len() == 0 {
        return Ok(());
    }
    let target = array_of(env, target)?;
    target.assert_mutable(env)?;
    target.append_from(source, 0, source.len());
    Ok(())
}

#[repr(C)]
pub(crate) struct ArrayObject {
    base: crate::object::RObject,
    storage: ArrayStorage,
}

unsafe impl crate::object::ObjectType for ArrayObject {
    const TYPE: core::ffi::c_int = crate::object::ARRAY;
}

const _: () = assert!(core::mem::offset_of!(ArrayObject, storage) == 48);
const _: () = assert!(core::mem::size_of::<ArrayObject>() == 48 + core::mem::size_of::<ArrayStorage>());

pub(crate) type ArrayHandle = Gc<ArrayObject>;

// Each method takes the collector's recursive lock, so a caller can hold an
// outer GcLock to make several calls atomic.
impl Gc<ArrayObject> {
    /// An empty Array of class `klass` with room for `capacity` elements.
    pub(crate) fn allocate(klass: Value, capacity: usize) -> RubyResult<Self> {
        let array = Self::allocate_cell(klass.to_bits() as *mut c_void)?;
        let storage = array.storage();
        unsafe { storage.write(ArrayStorage::empty()) };
        array.with(|storage| storage.grow(capacity));
        Ok(array)
    }

    pub(crate) fn create(capacity: usize) -> RubyResult<(Self, Value)> {
        let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Array) };
        let array = Self::allocate(Value::from_bits(klass as u64), capacity)?;
        Ok((array, array.value()))
    }

    fn storage(&self) -> *mut ArrayStorage {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).storage) }
    }

    // `operation` must not reach this Array through another handle.
    fn with<R>(&self, operation: impl FnOnce(&mut ArrayStorage) -> R) -> R {
        let _lock = crate::gc::GcLock::new();
        operation(unsafe { &mut *self.storage() })
    }

    // Gives `operation` this Array's storage and `source`'s, which is None
    // when `source` is this Array.
    fn with_source<R>(&self, source: Self, operation: impl FnOnce(&mut ArrayStorage, Option<&ArrayStorage>) -> R) -> R {
        let _lock = crate::gc::GcLock::new();
        let source = if source.as_ptr() == self.as_ptr() { None } else { Some(unsafe { &*source.storage() }) };
        operation(unsafe { &mut *self.storage() }, source)
    }

    // A new Array built from, and possibly taking from, this one's storage.
    fn derive_mut<R>(&self, operation: impl FnOnce(&mut ArrayStorage, &mut ArrayStorage) -> R) -> RubyResult<(Self, R)> {
        let (result, _) = Self::create(0)?;
        let _lock = crate::gc::GcLock::new();
        let outcome = operation(unsafe { &mut *self.storage() }, unsafe { &mut *result.storage() });
        Ok((result, outcome))
    }

    // A new Array holding this one's elements followed by `other`'s, unless
    // the result would be too large.
    fn concatenated(&self, other: Self) -> RubyResult<(Self, bool)> {
        let (result, _) = Self::create(0)?;
        let _lock = crate::gc::GcLock::new();
        let (left, right) = unsafe { (&*self.storage(), &*other.storage()) };
        let copied = unsafe { &mut *result.storage() }.concat_from(left, right);
        Ok((result, copied))
    }

    // A new Array built from this one's storage.
    fn derive<R>(&self, operation: impl FnOnce(&ArrayStorage, &mut ArrayStorage) -> R) -> RubyResult<(Self, R)> {
        let (result, _) = Self::create(0)?;
        let _lock = crate::gc::GcLock::new();
        let outcome = operation(unsafe { &*self.storage() }, unsafe { &mut *result.storage() });
        Ok((result, outcome))
    }

    pub(crate) fn copy(&self) -> RubyResult<Self> {
        let (copy, ()) = self.derive(|source, copy| copy.append_from(Some(source), 0, source.len()))?;
        Ok(copy)
    }

    // A new Array holding the elements after the first `offset`.
    fn copy_tail(&self, offset: u64) -> RubyResult<Value> {
        let (copy, ()) = self.derive(|source, copy| source.copy_portion_to(copy, offset, crate::array_storage::PORTION_DROP))?;
        Ok(copy.value())
    }

    fn assert_mutable(&self, env: *mut c_void) -> RubyResult<()> {
        crate::assert_not_frozen(env, self.value())
    }

    pub(crate) fn len(&self) -> usize {
        self.with(|storage| storage.len())
    }

    /// The destination is an exclusively borrowed argument stack.
    pub(crate) unsafe fn copy_arguments_to(&self, destination: *mut ArrayStorage, count: usize) {
        self.with(|source| unsafe { (*destination).append_from(Some(source), 0, count) });
    }

    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        self.with(|storage| storage.get(index))
    }

    /// The element at a possibly negative index, or nil.
    pub(crate) fn at(&self, index: i64) -> Value {
        self.with(|storage| storage.at(index))
    }

    /// Stores `value` at `index`, filling any gap with nil.
    pub(crate) fn set(&self, index: usize, value: Value) {
        self.with(|storage| storage.set(index, value));
    }

    pub(crate) fn push(&self, value: Value) {
        self.with(|storage| storage.push(value));
    }

    pub(crate) fn resize(&self, size: usize, filler: Value) {
        self.with(|storage| storage.resize(size, filler));
    }

    pub(crate) fn erase(&self, start: usize, end: usize) {
        self.with(|storage| storage.erase(start, end));
    }

    /// Keeps the elements `keep` accepts.
    ///
    /// # Safety
    ///
    /// `keep` must not run Ruby code or touch this Array.
    pub(crate) unsafe fn retain(&self, keep: impl FnMut(Value) -> bool) {
        self.with(|storage| storage.retain(keep));
    }

    /// Overwrites an existing element; does nothing past the end.
    fn replace_existing(&self, index: usize, value: Value) {
        self.with(|storage| storage.replace_existing(index, value));
    }

    /// Swaps two existing elements; does nothing past the end.
    fn swap_existing(&self, left: usize, right: usize) {
        self.with(|storage| storage.swap_existing(left, right));
    }

    pub(crate) fn take_at(&self, index: i64, frozen: bool) -> Result<Value, crate::array_storage::Frozen> {
        self.with(|storage| storage.take_at(index, frozen))
    }

    pub(crate) fn append_from(&self, source: Self, start: usize, count: usize) {
        self.with_source(source, |storage, source| storage.append_from(source, start, count));
    }

    /// Replaces `width` elements from `start` with `replacement`'s elements,
    /// or with `value` when there's no replacement. Also returns the length
    /// before the splice.
    fn splice(&self, start: i64, width: i64, replacement: Option<Self>, value: Value, frozen: bool) -> (crate::array_storage::AssignmentResult, usize) {
        use crate::array_storage::Replacement;
        let _lock = crate::gc::GcLock::new();
        let storage = unsafe { &mut *self.storage() };
        let length = storage.len();
        let status = match replacement {
            None => storage.splice(start, width, Replacement::Value(value), frozen),
            Some(source) if source.as_ptr() == self.as_ptr() => storage.splice(start, width, Replacement::Itself, frozen),
            Some(source) => storage.splice(start, width, Replacement::Array(unsafe { &*source.storage() }), frozen),
        };
        (status, length)
    }

    /// Appends `count` elements of `source` from `start`, padding with nil
    /// past its end. False when the result would be too large.
    fn append_padded_from(&self, source: Self, start: usize, count: usize) -> bool {
        self.with_source(source, |storage, source| storage.append_padded_from(source, start, count))
    }

    /// Copies `source`'s elements over this Array's.
    fn replace_with(&self, source: Self) {
        self.with_source(source, |storage, source| storage.replace_with(source));
    }

    /// Takes `source`'s buffer, leaving it empty.
    fn move_from(&self, source: Self) {
        let _lock = crate::gc::GcLock::new();
        let source = if source.as_ptr() == self.as_ptr() { None } else { Some(unsafe { &mut *source.storage() }) };
        unsafe { (*self.storage()).take_buffer_from(source) };
    }

    fn initialize_storage(&self, length: usize, value: Value, by_block: bool) {
        self.with(|storage| storage.initialize(length, value, by_block));
    }

    fn fill_storage(&self, start: usize, length: i64, value: Value, by_block: bool) -> bool {
        self.with(|storage| storage.fill(start, length, value, by_block))
    }

    fn compact(&self) -> bool {
        self.with(|storage| storage.compact())
    }

    fn rotate(&self, count: i64) {
        self.with(|storage| storage.rotate(count));
    }

    fn reverse(&self) {
        self.with(|storage| storage.reverse_all());
    }

    pub(crate) fn store(&self, block: &Block, index: usize, element: Value) -> RubyResult<()> {
        self.assert_mutable(block.env)?;
        self.set(index, element);
        Ok(())
    }

    fn erase_range(&self, block: &Block, start: usize, end: usize) -> RubyResult<()> {
        self.assert_mutable(block.env)?;
        self.erase(start, end);
        Ok(())
    }
}

pub(crate) fn construct_array(klass: Value) -> RubyResult<Value> {
    Gc::<ArrayObject>::allocate(klass, 10).map(|array| array.value())
}

/// A copy of an Array for dup and clone.
///
/// # Safety
///
/// `source` is a live Array.
pub(crate) unsafe fn copy_array(_env: *mut c_void, source: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let Some(original) = Gc::<ArrayObject>::from_value(source) else {
        return Ok(source);
    };
    let klass = Value::from_bits(crate::object::value_class(source) as u64);
    let copy = Gc::<ArrayObject>::allocate(klass, original.len())?;
    unsafe { crate::object::nat_rust_copy_object_header(copy.as_ptr().cast(), source.to_bits() as *const c_void) };
    copy.append_from(original, 0, original.len());
    Ok(copy.value())
}

/// # Safety
///
/// `object` is an Array being destroyed by the collector.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { (*object.cast::<ArrayObject>()).storage.free_buffer() };
}

/// # Safety
///
/// `object` is a live Array. The visitor and outcome slots must be valid.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, payload: *mut u64) -> Status {
    unsafe { (*object.cast::<ArrayObject>()).storage.trace(visitor, payload) }
}

fn array_inspect(env: *mut c_void, array: &ArrayHandle, slot: *mut *const RecursionFrame) -> RubyResult<Value> {
    let result = unsafe {
        with_inspection(slot, array.as_ptr().cast(), |recursive| {
            let mut payload = 0;
            let empty = array.len() == 0;
            let prefix = if recursive { c"[...]" } else if empty { c"[]" } else { c"[" };
            let status = nat_rust_string_create(
                prefix.as_ptr(), empty && !recursive, &mut payload,
            );
            let output = read_value_outcome(status, payload)?;
            if recursive || empty {
                return Ok(output);
            }

            let mut index = 0;
            while let Some(item) = array.get(index) {
                let status = nat_rust_array_inspect_item(env, item, &mut payload);
                let rendered = read_value_outcome(status, payload)?;
                let comma = if index == 0 { core::ptr::null() } else { c", ".as_ptr() };
                let status = nat_rust_string_append_parts(
                    output, comma, rendered, core::ptr::null(), &mut payload,
                );
                read_outcome(status, payload)?;
                index = index.wrapping_add(1);
            }
            let status = nat_rust_string_append_parts(
                output, c"]".as_ptr(), Value::NIL, core::ptr::null(), &mut payload,
            );
            read_outcome(status, payload)?;
            Ok(output)
        })
    };
    result
}

fn array_hash(env: *mut c_void, array: &ArrayHandle, slot: *mut *const RecursionFrame) -> RubyResult<Value> {
    let result = unsafe {
        with_hashing(slot, array.as_ptr().cast(), |recursive| {
            if recursive {
                return Ok(Value::NIL);
            }
            let mut digest = ORDERED_HASH_SEED;
            let mut index = 0;
            while let Some(item) = array.get(index) {
                let component = value_hash(env, item)?;
                if !component.is_nil() {
                    if !redundant_hash_item(env, array, item)? {
                        digest = append_hash(digest, hash_as_i64(env, component)?);
                    }
                }
                index = index.wrapping_add(1);
            }
            box_hash(digest)
        })
    };
    result
}

// An equivalent recursive Array already contributes this digest.
fn redundant_hash_item(env: *mut c_void, array: &ArrayHandle, item: Value) -> RubyResult<bool> {
    let Some(other) = ArrayHandle::from_value(item) else {
        return Ok(false);
    };
    if other.len() != array.len() {
        return Ok(false);
    }
    if other.as_ptr() == array.as_ptr() {
        return Ok(true);
    }
    let slot: *mut *const RecursionFrame = unsafe { nat_rust_fiber_recursion_slot() }.cast();
    array_compare_equal(env, array, &other, slot, true)
}

// The separator for Array#join: the argument, else `$,`, else "".
fn join_separator(env: *mut c_void, separator: Value) -> RubyResult<Value> {
    extern "C" {
        fn nat_rust_encoding_object(number: usize) -> *mut c_void;
    }
    let separator = if separator.is_nil() { crate::read_global(env, c"$,")? } else { separator };
    if separator.is_nil() {
        const US_ASCII: usize = 2;
        return crate::string_object::string_from_bytes(b"".as_ptr(), 0, unsafe { nat_rust_encoding_object(US_ASCII) });
    }
    crate::value::coerce_value(env, separator, crate::value::ValueConversion::String)
}

// An element of Array#join as a String, or an Array to join recursively
// (the second field).
fn join_item(env: *mut c_void, item: Value) -> RubyResult<(Value, bool)> {
    use crate::object::{is_array, is_integer, is_string};
    if is_array(item) {
        return Ok((item, true));
    }
    if is_string(item) {
        return Ok((item, false));
    }
    if is_integer(item) {
        return Ok((crate::send_with_arguments(env, item, c"to_s", &[])?, false));
    }
    if crate::responds_to(env, item, c"to_str")? {
        let converted = crate::send_with_arguments(env, item, c"to_str", &[])?;
        if !converted.is_nil() {
            return Ok((converted, false));
        }
    }
    if crate::responds_to(env, item, c"to_ary")? {
        let converted = crate::send_with_arguments(env, item, c"to_ary", &[])?;
        if !converted.is_nil() {
            return Ok((converted, true));
        }
    }
    let mut item = item;
    if crate::responds_to(env, item, c"to_s")? {
        item = crate::send_with_arguments(env, item, c"to_s", &[])?;
    }
    if is_string(item) {
        return Ok((item, false));
    }
    crate::errors::raise(env, c"NoMethodError", &[crate::errors::Part::Text(b"needed to_str, to_ary, or to_s")])
}

// The Array owner and recursion slot must stay live across Ruby callbacks.
unsafe fn join(
    env: *mut c_void,
    array: &ArrayHandle,
    separator: Value,
    slot: *mut *const RecursionFrame,
    ) -> RubyResult<Value> {
    unsafe {
        with_joining(slot, array.as_ptr().cast(), |recursive| {
            let mut payload = 0;
            if recursive {
                let status = array_join_recursive(env, &mut payload);
                return read_value_outcome(status, payload);
            }
            if array.len() == 0 {
                let status = nat_rust_string_create(c"".as_ptr(), true, &mut payload);
                return read_value_outcome(status, payload);
            }
            let separator = join_separator(env, separator)?;
            let status = nat_rust_string_create(c"".as_ptr(), false, &mut payload);
            let output = read_value_outcome(status, payload)?;
            let mut index = 0;
            while let Some(item) = array.get(index) {
                if index != 0 {
                    let status = nat_rust_string_append_parts(
                        output, core::ptr::null(), separator, core::ptr::null(), &mut payload,
                    );
                    read_outcome(status, payload)?;
                }
                let (mut item, nested) = join_item(env, item)?;
                if nested {
                    if let Some(child) = ArrayHandle::from_value(item) {
                        item = join(env, &child, separator, slot)?;
                    }
                }
                let status = nat_rust_array_join_append(
                    env, output, item, index == 0, &mut payload,
                );
                read_outcome(status, payload)?;
                index = index.wrapping_add(1);
            }
            Ok(output)
        })
    }
}

fn fetch(
    array: &ArrayHandle,
    block: &mut Block,
    original_index: Value,
    default_value: Option<Value>,
) -> RubyResult<Value> {
    let has_block = !block.block.is_null();
    let mut payload = 0;
    if has_block && default_value.is_some() {
        block.warn_overrides_default()?;
    }

    let index = crate::integer_methods::integer_to_i64(block.env, original_index)?;
    let size = array.len();
    if let Some(value) = resolve_index(size, index).and_then(|index| array.get(index)) {
        return Ok(value);
    }
    if has_block {
        return block.run(&[original_index]);
    }
    if let Some(value) = default_value {
        return Ok(value);
    }
    let status = unsafe {
        array_fetch_error(block.env, index, size, &mut payload)
    };
    read_value_outcome(status, payload)
}

fn find_association(
    env: *mut c_void,
    array: &ArrayHandle,
    needle: Value,
    column: usize,
) -> RubyResult<Value> {
    let mut index = 0;
    while let Some(item) = array.get(index) {
        let row = try_convert_array(env, item)?;
        if let Some(key) = ArrayHandle::from_value(row).and_then(|row| row.get(column)) {
            if elements_equal(env, key, needle, Comparison::Equal)? {
                return Ok(row);
            }
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::NIL)
}

fn equal(
    env: *mut c_void,
    left: &ArrayHandle,
    right: &ArrayHandle,
    comparison: Comparison,
) -> RubyResult<bool> {
    let mut index = 0;
    loop {
        let Some(element) = left.get(index) else {
            return Ok(true);
        };
        let peer = right.get(index).unwrap_or(Value::NIL);
        if !elements_equal(env, element, peer, comparison)? {
            return Ok(false);
        }
        // == checks lengths again after a callback. eql? follows the live
        // receiver and reads nil if the peer's slot has disappeared.
        if comparison == Comparison::Equal && left.len() != right.len() {
            return Ok(false);
        }
        index = index.wrapping_add(1);
    }
}

fn array_compare_equal(env: *mut c_void, left: &ArrayHandle, right: &ArrayHandle, slot: *mut *const RecursionFrame, strict: bool) -> RubyResult<bool> {
    let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
    let result = if left.len() != right.len() {
        Ok(false)
    } else {
        unsafe {
            with_comparison(slot, left.as_ptr().cast(), right.as_ptr().cast(), comparison, |recursive| {
                if recursive {
                    return Ok(true);
                }
                equal(env, left, right, comparison)
            })
        }
    };
    result
}

fn order(
    env: *mut c_void,
    left: &ArrayHandle,
    right: &ArrayHandle,
    recursive: bool,
) -> RubyResult<Value> {
    let zero = Value::from_nonnegative_fixnum(0);
    let count = if recursive {
        0
    } else {
        left.len().min(right.len())
    };
    let mut index = 0;
    while index < count {
        let left_element = left.get(index).unwrap_or(Value::NIL);
        let right_element = right.get(index).unwrap_or(Value::NIL);
        let result = compare_elements(env, left_element, right_element, Comparison::Order)?;
        if result.to_bits() != zero.to_bits() {
            return Ok(result);
        }
        index = index.wrapping_add(1);
    }

    Ok(match left.len().cmp(&right.len()) {
        core::cmp::Ordering::Less => Value::NEGATIVE_ONE,
        core::cmp::Ordering::Equal => zero,
        core::cmp::Ordering::Greater => Value::from_nonnegative_fixnum(1),
    })
}

fn array_compare_order(env: *mut c_void, left: &ArrayHandle, right: &ArrayHandle, slot: *mut *const RecursionFrame) -> RubyResult<Value> {
    let result = unsafe {
        with_comparison(slot, left.as_ptr().cast(), right.as_ptr().cast(), Comparison::Order, |recursive| {
            order(env, left, right, recursive)
        })
    };
    result
}

fn search_matches(block: &mut Block, element: Value, needle: Option<Value>) -> RubyResult<bool> {
    match needle {
        Some(needle) => elements_equal(block.env, element, needle, Comparison::Equal),
        None => Ok(block.run(&[element])?.is_truthy()),
    }
}

fn find_index(
    array: &ArrayHandle,
    block: &mut Block,
    needle: Option<Value>,
    reverse: bool,
) -> RubyResult<Value> {
    let mut cursor = if reverse { array.len() } else { 0 };
    loop {
        let index = if reverse {
            let Some(index) = cursor.checked_sub(1) else {
                return Ok(Value::NIL);
            };
            index
        } else {
            cursor
        };
        let Some(element) = array.get(index) else {
            return Ok(Value::NIL);
        };
        if search_matches(block, element, needle)? {
            return Ok(Value::from_nonnegative_fixnum(index));
        }
        // Reverse block searches clamp the cursor after a resize. Equality
        // searches stop if their next index has disappeared.
        cursor = if reverse {
            if needle.is_none() {
                index.min(array.len())
            } else {
                index
            }
        } else {
            index.wrapping_add(1)
        };
    }
}

fn delete(array: &ArrayHandle, block: &mut Block, target: Value) -> RubyResult<Value> {
    let mut last_match = target;
    let mut read = 0;
    let mut kept = 0;
    while let Some(element) = array.get(read) {
        if elements_equal(block.env, element, target, Comparison::Equal)? {
            last_match = element;
        } else {
            if read != kept {
                array.store(block, kept, element)?;
            }
            kept = kept.wrapping_add(1);
        }
        read = read.wrapping_add(1);
    }

    let length = array.len();
    if kept == length {
        return if block.block.is_null() {
            Ok(Value::NIL)
        } else {
            block.run(&[target])
        };
    }

    // Comparisons may observe each survivor being moved down, but the tail
    // is removed only if the scan finishes normally.
    array.erase_range(block, kept, length)?;
    Ok(last_match)
}

/// Pushes a value onto an Array.
///
/// Does nothing when `array` isn't an Array.
pub(crate) fn collect_array_element(array: Value, value: Value) {
    if let Some(array) = Gc::<ArrayObject>::from_value(array) {
        array.push(value);
    }
}

pub(crate) fn array_pair(first: Value, second: Value) -> RubyResult<Value> {
    let (pair, result) = ArrayHandle::create(2)?;
    let _lock = crate::gc::GcLock::new();
    pair.push(first);
    pair.push(second);
    Ok(result)
}

fn array_conversion(
    env: *mut c_void, input: Value, method: &CStr, ) -> RubyResult<Option<Value>> {
    if ArrayHandle::from_value(input).is_some() {
        return Ok(Some(input));
    }
    let Some(array) = unsafe { call_optional_conversion(env, input, method) }? else {
        return Ok(None);
    };
    if array.is_nil() {
        return Ok(None);
    }
    if ArrayHandle::from_value(array).is_some() {
        return Ok(Some(array));
    }
    conversion_error(env, input, c"Array", ConversionError::BadResult(method, array)).map(Some)
}

pub(crate) fn singleton_array(env: *mut c_void, input: Value) -> RubyResult<(ArrayHandle, Value)> {
    let (array, value) = ArrayHandle::create(1)?;
    let no_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    array.store(&no_block, 0, input)?;
    Ok((array, value))
}

pub(crate) fn destructure_array(env: *mut c_void, input: Value) -> RubyResult<(ArrayHandle, Value)> {
    match array_conversion(env, input, c"to_ary")? {
        Some(source) => array_snapshot(env, source),
        None => singleton_array(env, input),
    }
}

fn array_snapshot(env: *mut c_void, source: Value) -> RubyResult<(ArrayHandle, Value)> {
    let (array, copy) = ArrayHandle::create(0)?;
    append_array(env, copy, source)?;
    Ok((array, copy))
}

pub(crate) fn append_splat(
    env: *mut c_void, destination: Value, input: Value, ) -> RubyResult<()> {
    if input.is_nil() {
        return Ok(());
    }
    if let Some(source) = array_conversion(env, input, c"to_a")? {
        return append_array(env, destination, source);
    }
    let Some(array) = ArrayHandle::from_value(destination) else {
        // The compiler always supplies an Array destination.
        return conversion_error(env, destination, c"Array", ConversionError::Implicit).map(|_| ());
    };
    let no_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    array.store(&no_block, array.len(), input)
}

pub(crate) fn case_equal(
    env: *mut c_void, input: Value, pattern: Value, splat: bool, ) -> RubyResult<Value> {
    if !splat {
        return crate::send_operation(env, pattern, c"===", input);
    }
    if pattern.is_nil() {
        return Ok(Value::from_bool(false));
    }
    let Some(source) = array_conversion(env, pattern, c"to_a")? else {
        return crate::send_operation(env, pattern, c"===", input);
    };
    // Pattern callbacks may modify the source array. Match against the
    // elements captured by the splat before dispatching the first callback.
    let (patterns, snapshot) = array_snapshot(env, source)?;
    let mut index = 0;
    while let Some(item) = patterns.get(index) {
        let matched = crate::send_operation(env, item, c"===", input)?;
        core::hint::black_box(snapshot);
        if matched.is_truthy() {
            return Ok(Value::from_bool(true));
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::from_bool(false))
}

// The caller keeps the destination Array live for the entire store.
pub(crate) unsafe fn store_value(
    array: *mut c_void,
    block: &Block,
    index: usize,
    value: Value,
) -> RubyResult<()> {
    let array = array_of(block.env, Value::from_bits(array as u64))?;
    array.assert_mutable(block.env)?;
    let _lock = crate::gc::GcLock::new();
    array.set(index, value);
    Ok(())
}

/// # Safety
///
/// The argument frame and block context must stay live across calls.
/// The frame must have at least count elements.
pub(crate) unsafe fn fetch_values(
    args: *const c_void,
    count: usize,
    block: &mut Block,
    mut fetch: impl FnMut(&mut Block, Value) -> RubyResult<Value>,
) -> RubyResult<Value> {
    let (destination, result) = ArrayHandle::create(count)?;
    let mut index = 0;
    while index < count {
        let key = unsafe { nat_rust_argument_value(args, index) };
        let value = fetch(block, key)?;
        destination.store(block, index, value)?;
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn each(array: &ArrayHandle, block: &mut Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        block.run(&[element])?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn each_index(array: &ArrayHandle, block: &mut Block) -> RubyResult<()> {
    let mut index = 0;
    while index < array.len() {
        // The backing buffer stores at least one machine word per index,
        // so a valid index fits in a fixnum.
        block.run(&[Value::from_nonnegative_fixnum(index)])?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn reverse_each(array: &ArrayHandle, block: &mut Block) -> RubyResult<()> {
    let mut remaining = array.len();
    while remaining != 0 {
        remaining = remaining.wrapping_sub(1);
        let Some(element) = array.get(remaining) else {
            break;
        };
        block.run(&[element])?;
        // A block can delete unread elements. Growth leaves the cursor alone.
        remaining = remaining.min(array.len());
    }
    Ok(())
}

fn drop_while(array: &ArrayHandle, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    // The block can mutate the array, so read its current contents each time.
    while let Some(element) = array.get(index) {
        let result = block.run(&[element])?;
        if !result.is_truthy() {
            break;
        }
        // A valid index into an array of machine words is below usize::MAX.
        index = index.wrapping_add(1);
    }
    Ok(index as u64)
}

pub(crate) enum ArrayTraversal {
    Each,
    EachIndex,
    ReverseEach,
    DropWhile,
}

fn traverse_array(env: *mut c_void, block: *mut c_void, array: &ArrayHandle, traversal: ArrayTraversal) -> RubyResult<Value> {
    if block.is_null() {
        let (name, sized) = match traversal {
            ArrayTraversal::Each => (c"each", true),
            ArrayTraversal::EachIndex => (c"each_index", true),
            ArrayTraversal::ReverseEach => (c"reverse_each", true),
            ArrayTraversal::DropWhile => (c"drop_while", false),
        };
        return array_enumerator(env, array.as_ptr().cast(), name, sized);
    }

    let mut block = unsafe { Block::new(env, block) };
    let result = (|| {
        match traversal {
            ArrayTraversal::Each => each(array, &mut block)?,
            ArrayTraversal::EachIndex => each_index(array, &mut block)?,
            ArrayTraversal::ReverseEach => reverse_each(array, &mut block)?,
            ArrayTraversal::DropWhile => {
                let offset = drop_while(array, &mut block)?;
                return array.copy_tail(offset);
            }
        }
        Ok(array.value())
    })();
    result
}

fn map(copy: &ArrayHandle, block: &mut Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = copy.get(index) {
        let mapped = block.run(&[element])?;
        // The copy is private to map, so the block cannot change its length.
        copy.replace_existing(index, mapped);
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn map_in_place(array: &ArrayHandle, block: &mut Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        let mapped = block.run(&[element])?;
        // The block can shrink or freeze the receiver before this store.
        array.store(block, index, mapped)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn map_array(env: *mut c_void, block: *mut c_void, array: &ArrayHandle, in_place: bool) -> RubyResult<Value> {
    if block.is_null() {
        let name = if in_place { c"map!" } else { c"map" };
        return array_enumerator(env, array.as_ptr().cast(), name, true);
    }

    let mut block = unsafe { Block::new(env, block) };
    let result = (|| {
        if in_place {
            array.assert_mutable(env)?;
            map_in_place(array, &mut block)?;
            Ok(array.value())
        } else {
            let copy = array.copy()?;
            map(&copy, &mut block)?;
            Ok(copy.value())
        }
    })();
    result
}

fn filter(copy: &ArrayHandle, block: &mut Block, keep_truthy: bool) -> RubyResult<usize> {
    let mut read = 0;
    let mut write = 0;
    // Callbacks can mutate the receiver, but only this function sees the copy.
    while let Some(element) = copy.get(read) {
        if block.run(&[element])?.is_truthy() == keep_truthy {
            if read != write {
                copy.replace_existing(write, element);
            }
            write = write.wrapping_add(1);
        }
        read = read.wrapping_add(1);
    }
    Ok(write)
}

fn filter_in_place(array: &ArrayHandle, block: &mut Block, keep_truthy: bool) -> RubyResult<bool> {
    let mut read = 0;
    let mut write = 0;
    let outcome: RubyResult<()> = (|| {
        while let Some(element) = array.get(read) {
            if block.run(&[element])?.is_truthy() == keep_truthy {
                if write != read {
                    array.store(block, write, element)?;
                }
                write = write.wrapping_add(1);
            }
            read = read.wrapping_add(1);
        }
        Ok(())
    })();

    let changed = write != read;
    if changed && write < array.len() {
        // Remove the gap while preserving the unread tail, even on an exit.
        // A failure here takes precedence over the pending block outcome.
        let _scope = match outcome {
            Err(RubyExit::Exception(exception)) => {
                Some(unsafe { ExceptionScope::enter(block.env, exception, true) })
            }
            _ => None,
        };
        array.erase_range(block, write, read)?;
    }
    outcome.map(|()| changed)
}

pub(crate) enum ArrayFilter {
    Select,
    Reject,
    SelectInPlace,
    RejectInPlace,
    KeepIf,
    DeleteIf,
}

enum FilterReturn {
    Copy,
    SelfIfChanged,
    AlwaysSelf,
}

fn filter_array(env: *mut c_void, block: *mut c_void, array: &ArrayHandle, operation: ArrayFilter) -> RubyResult<Value> {
    let (name, keep_truthy, result) = match operation {
        ArrayFilter::Select => (c"select", true, FilterReturn::Copy),
        ArrayFilter::Reject => (c"reject", false, FilterReturn::Copy),
        ArrayFilter::SelectInPlace => (c"select!", true, FilterReturn::SelfIfChanged),
        ArrayFilter::RejectInPlace => (c"reject!", false, FilterReturn::SelfIfChanged),
        ArrayFilter::KeepIf => (c"keep_if", true, FilterReturn::AlwaysSelf),
        ArrayFilter::DeleteIf => (c"delete_if", false, FilterReturn::AlwaysSelf),
    };
    if block.is_null() {
        return array_enumerator(env, array.as_ptr().cast(), name, true);
    }

    let mut block = unsafe { Block::new(env, block) };
    let outcome = (|| {
        if matches!(result, FilterReturn::Copy) {
            let copy = array.copy()?;
            let size = filter(&copy, &mut block, keep_truthy)?;
            if size < copy.len() {
                copy.resize(size, Value::NIL);
            }
            return Ok(copy.value());
        }

        array.assert_mutable(env)?;
        let changed = filter_in_place(array, &mut block, keep_truthy)?;
        if changed || matches!(result, FilterReturn::AlwaysSelf) {
            Ok(array.value())
        } else {
            Ok(Value::NIL)
        }
    })();
    outcome
}

fn compare(block: &mut Block, left: Value, right: Value) -> RubyResult<i64> {
    let block_result = if block.block.is_null() {
        None
    } else {
        Some(block.run(&[left, right])?)
    };
    let result = match block_result {
        Some(result) => result,
        None => crate::send_with_arguments(block.env, left, c"<=>", &[right])?,
    };
    if result.is_nil() {
        return comparison_failed(block, left, right);
    }
    crate::integer_methods::integer_to_i64(block.env, result)
}

fn comparison_failed<T>(block: &Block, left: Value, right: Value) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    let left_class = crate::object::real_class(left);
    let right_class = crate::object::real_class(right);
    raise(
        block.env, c"ArgumentError",
        &[Part::Text(b"comparison of "), Part::Display(left_class), Part::Text(b" with "), Part::Display(right_class), Part::Text(b" failed")],
    )
}

fn extreme(
    array: &ArrayHandle,
    count: Value,
    preferred: core::cmp::Ordering,
    block: &mut Block,
) -> RubyResult<Value> {
    if !count.is_nil() {
        return ranked_extremes(array, count, preferred, block);
    }

    let Some(mut best) = array.get(0) else {
        return Ok(Value::NIL);
    };
    let mut index = 1;
    while let Some(item) = array.get(index) {
        if compare(block, item, best)?.cmp(&0) == preferred {
            best = item;
        }
        index = index.wrapping_add(1);
    }
    Ok(best)
}

fn ranked_extremes(
    array: &ArrayHandle,
    count: Value,
    preferred: core::cmp::Ordering,
    block: &mut Block,
) -> RubyResult<Value> {
    let mut payload = 0;
    let count = crate::integer_methods::integer_to_i64(block.env, count)?;
    if count < 0 {
        let status = unsafe {
            array_extreme_count_error(block.env, count, &mut payload)
        };
        return read_value_outcome(status, payload);
    }
    let limit = count as usize;
    let (ranked, result) = ArrayHandle::create(limit.min(array.len()))?;
    if limit == 0 {
        return Ok(result);
    }

    let source = array.copy()?;
    let mut index = 0;
    while let Some(item) = source.get(index) {
        let mut position = 0;
        while let Some(candidate) = ranked.get(position) {
            if compare(block, item, candidate)?.cmp(&0) == preferred {
                break;
            }
            position = position.wrapping_add(1);
        }
        if position < limit {
            let size = ranked.len();
            let mut slot = if size < limit {
                ranked.store(block, size, item)?;
                size
            } else {
                let last = size.wrapping_sub(1);
                // The private Array is full. Discard its lowest-ranked item.
                ranked.replace_existing(last, item);
                last
            };
            while slot > position {
                let previous = slot.wrapping_sub(1);
                ranked.swap_existing(previous, slot);
                slot = previous;
            }
        }
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn minmax(array: &ArrayHandle, block: &mut Block) -> RubyResult<Value> {
    let (min, max) = if let Some(first) = array.get(0) {
        let mut min = first;
        let mut max = first;
        let mut index = 1;
        while let Some(item) = array.get(index) {
            if compare(block, item, max)? > 0 {
                max = item;
            }
            if compare(block, item, min)? < 0 {
                min = item;
            }
            index = index.wrapping_add(1);
        }
        (min, max)
    } else {
        (Value::NIL, Value::NIL)
    };

    array_pair(min, max)
}

fn sort_less(block: &mut Block, left: Value, right: Value) -> RubyResult<bool> {
    let block_result = if block.block.is_null() {
        None
    } else {
        Some(block.run(&[left, right])?)
    };
    if let Some(result) = block_result {
        if crate::responds_to(block.env, result, c"<")? {
            return Ok(crate::send_with_arguments(block.env, result, c"<", &[Value::from_fixnum(0)])?.is_truthy());
        }
        use crate::errors::{raise, Part};
        let class = crate::object::real_class(result);
        return raise(
            block.env, c"ArgumentError",
            &[Part::Text(b"comparison of "), Part::Display(class), Part::Text(b" with 0 failed")],
        );
    }
    let result = crate::send_with_arguments(block.env, left, c"<=>", &[right])?;
    if !crate::object::is_integer(result) {
        return comparison_failed(block, left, right);
    }
    Ok(crate::integer_methods::compare_integers(result, Value::from_fixnum(0)) == core::cmp::Ordering::Less)
}

// Both arrays, if present, have the same initialized range and are private to
// the sort. Ruby callbacks cannot mutate either backing buffer.
fn sort_range(
    copy: &ArrayHandle,
    keys: Option<&ArrayHandle>,
    block: &mut Block,
    start: usize,
    end: usize,
) -> RubyResult<()> {
    if end.wrapping_sub(start) < 2 {
        return Ok(());
    }

    let last = end.wrapping_sub(1);
    let comparisons = keys.unwrap_or(copy);
    let pivot = comparisons.get(last).unwrap_or(Value::NIL);
    let mut partition = start;
    let mut index = start;
    while index < last {
        let value = comparisons.get(index).unwrap_or(Value::NIL);
        if sort_less(block, value, pivot)? {
            copy.swap_existing(index, partition);
            if let Some(keys) = keys {
                keys.swap_existing(index, partition);
            }
            partition = partition.wrapping_add(1);
        }
        index = index.wrapping_add(1);
    }
    copy.swap_existing(last, partition);
    if let Some(keys) = keys {
        keys.swap_existing(last, partition);
    }
    {
        sort_range(copy, keys, block, start, partition)?;
        sort_range(copy, keys, block, partition.wrapping_add(1), end)
    }
}

fn sort_by(
    array: &ArrayHandle,
    values: &ArrayHandle,
    keys: &ArrayHandle,
    block: &mut Block,
) -> RubyResult<u64> {
    let mut index = 0;
    // Read the live receiver after each callback. Keep completed entries in
    // two private Ruby arrays so the collector traces both values and keys.
    while let Some(value) = array.get(index) {
        let key = block.run(&[value])?;
        values.store(block, index, value)?;
        keys.store(block, index, key)?;
        index = index.wrapping_add(1);
    }

    let mut comparison =
        unsafe { Block::new(block.env, core::ptr::null_mut()) };
    sort_range(values, Some(keys), &mut comparison, 0, index)?;
    Ok(0)
}

fn array_of(env: *mut c_void, array: Value) -> RubyResult<Gc<ArrayObject>> {
    match Gc::<ArrayObject>::from_value(array) {
        Some(array) => Ok(array),
        None => {
            use crate::errors::{raise, Part};
            raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(array), Part::Text(b" (expected Array)")])
        }
    }
}

fn array_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn traverse_method(env: *mut c_void, array: Value, block: *mut c_void, traversal: ArrayTraversal) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    traverse_array(env, block, &handle, traversal)
}

fn filter_method(env: *mut c_void, array: Value, block: *mut c_void, operation: ArrayFilter) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    filter_array(env, block, &handle, operation)
}

fn map_method(env: *mut c_void, array: Value, block: *mut c_void, in_place: bool) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    map_array(env, block, &handle, in_place)
}

crate::rust_method::rust_method!(nat_rust_array_each, |env, array, _, _, block| traverse_method(env, array, block, ArrayTraversal::Each));
crate::rust_method::rust_method!(nat_rust_array_each_index, |env, array, _, _, block| traverse_method(env, array, block, ArrayTraversal::EachIndex));
crate::rust_method::rust_method!(nat_rust_array_reverse_each, |env, array, _, _, block| traverse_method(env, array, block, ArrayTraversal::ReverseEach));
crate::rust_method::rust_method!(nat_rust_array_drop_while, |env, array, _, _, block| traverse_method(env, array, block, ArrayTraversal::DropWhile));
crate::rust_method::rust_method!(nat_rust_array_map_method, |env, array, _, _, block| map_method(env, array, block, false));
crate::rust_method::rust_method!(nat_rust_array_map_bang, |env, array, _, _, block| map_method(env, array, block, true));
crate::rust_method::rust_method!(nat_rust_array_select, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::Select));
crate::rust_method::rust_method!(nat_rust_array_reject, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::Reject));
crate::rust_method::rust_method!(nat_rust_array_select_bang, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::SelectInPlace));
crate::rust_method::rust_method!(nat_rust_array_reject_bang, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::RejectInPlace));
crate::rust_method::rust_method!(nat_rust_array_keep_if, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::KeepIf));
crate::rust_method::rust_method!(nat_rust_array_delete_if, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::DeleteIf));
crate::rust_method::rust_method!(nat_rust_array_fetch_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let fallback = if args.len() > 1 { Some(args.get(1)) } else { None };
    let mut block = unsafe { Block::new(env, block) };
    fetch(&handle, &mut block, args.get(0), fallback)
});
crate::rust_method::rust_method!(nat_rust_array_fetch_values_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    unsafe { fetch_values(args.frame(), args.len(), &mut block, |block, index| fetch(&handle, block, index, None)) }
});

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

fn recursion_slot() -> *mut *const RecursionFrame {
    unsafe { nat_rust_fiber_recursion_slot() }.cast()
}

fn optional_argument(args: &crate::rust_method::MethodArgs) -> Value {
    if args.len() > 0 { args.get(0) } else { Value::NIL }
}

crate::rust_method::rust_method!(nat_rust_array_max, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    extreme(&handle, optional_argument(&args), core::cmp::Ordering::Greater, &mut block)
});
crate::rust_method::rust_method!(nat_rust_array_min, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    extreme(&handle, optional_argument(&args), core::cmp::Ordering::Less, &mut block)
});
crate::rust_method::rust_method!(nat_rust_array_minmax_method, |env, array, _, _, block| {
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    minmax(&handle, &mut block)
});
crate::rust_method::rust_method!(nat_rust_array_inspect_method, |env, array, _, _, _| {
    let handle = array_of(env, array)?;
    array_inspect(env, &handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_array_join_method, |env, array, args, _, _| {
    let handle = array_of(env, array)?;
    unsafe { join(env, &handle, optional_argument(&args), recursion_slot()) }
});
crate::rust_method::rust_method!(nat_rust_array_hash_method, |env, array, _, _, _| {
    let handle = array_of(env, array)?;
    array_hash(env, &handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_array_product_method, |env, array, args, _, block| {
    let mut block = unsafe { Block::new(env, block) };
    product(array, args.frame(), args.len(), &mut block)
});
crate::rust_method::rust_method!(nat_rust_array_values_at_method, |env, array, args, _, _| {
    let source = array_of(env, array)?;
    let (destination, result) = ArrayHandle::create(args.len())?;
    array_values_at(env, &source, &destination, args.frame(), args.len())?;
    Ok(result)
});

fn bsearch_method(env: *mut c_void, array: Value, block: *mut c_void, return_index: bool) -> RubyResult<Value> {
    if block.is_null() {
        let name = if return_index { c"bsearch_index" } else { c"bsearch" };
        let method = crate::value::intern_method_name(name)?;
        return crate::send_with_arguments(env, array, c"enum_for", &[method]);
    }
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    bsearch::array_index(handle.len(), &mut block, |index| handle.get(index).unwrap_or(Value::NIL))
        .map(|index| match index {
            Some(index) if return_index => Value::from_nonnegative_fixnum(index),
            Some(index) => handle.get(index).unwrap_or(Value::NIL),
            None => Value::NIL,
        })
}

fn association_method(env: *mut c_void, array: Value, needle: Value, column: usize) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    find_association(env, &handle, needle, column)
}

crate::rust_method::rust_method!(nat_rust_array_bsearch_method, |env, array, _, _, block| bsearch_method(env, array, block, false));
crate::rust_method::rust_method!(nat_rust_array_bsearch_index, |env, array, _, _, block| bsearch_method(env, array, block, true));
crate::rust_method::rust_method!(nat_rust_array_assoc, |env, array, args, _, _| association_method(env, array, args.get(0), 0));
crate::rust_method::rust_method!(nat_rust_array_rassoc, |env, array, args, _, _| association_method(env, array, args.get(0), 1));
crate::rust_method::rust_method!(nat_rust_array_delete_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    delete(&handle, &mut block, args.get(0))
});
crate::rust_method::rust_method!(nat_rust_array_intersect_p, |env, array, args, _, _| {
    let other = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::Array)?;
    let (left, right) = (array_of(env, array)?, array_of(env, other)?);
    let mut block = unsafe { Block::new(env, core::ptr::null_mut()) };
    Ok(Value::from_bool(intersects(&left, &right, &mut block)?))
});

// Array methods that work on the storage directly, under the collector lock.

const PORTION_FIRST: u8 = 0;
const PORTION_LAST: u8 = 1;
const PORTION_DROP: u8 = 2;

fn native_index(env: *mut c_void, value: Value) -> RubyResult<i64> {
    crate::integer_methods::integer_to_i64(env, value)
}

fn array_count(env: *mut c_void, value: Value, negative: &core::ffi::CStr) -> RubyResult<u64> {
    let count = native_index(env, value)?;
    if count < 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", negative);
    }
    Ok(count as u64)
}

fn new_array() -> RubyResult<(ArrayHandle, Value)> {
    ArrayHandle::create(0)
}

fn copy_portion(env: *mut c_void, array: Value, count: u64, portion: u8) -> RubyResult<Value> {
    let (result, ()) = array_of(env, array)?.derive(|source, result| source.copy_portion_to(result, count, portion))?;
    Ok(result.value())
}

fn take_at(env: *mut c_void, array: Value, index: i64) -> RubyResult<Value> {
    let frozen = crate::object::value_is_frozen(array);
    match array_of(env, array)?.take_at(index, frozen) {
        Ok(value) => Ok(value),
        Err(crate::array_storage::Frozen) => crate::assert_not_frozen(env, array).map(|()| Value::NIL),
    }
}

fn take_end(env: *mut c_void, array: Value, args: &crate::rust_method::MethodArgs, front: bool) -> RubyResult<Value> {
    crate::assert_not_frozen(env, array)?;
    if args.len() == 0 {
        return take_at(env, array, if front { 0 } else { -1 });
    }
    let requested = array_count(env, args.get(0), c"negative array size")?;
    // MRI rechecks freezing after coercion for a nonempty shift only.
    let frozen = front && crate::object::value_is_frozen(array);
    let source = array_of(env, array)?;
    let (result, taken) = source.derive_mut(|source, result| source.take_end_to(result, requested, front, frozen))?;
    if taken.is_err() {
        crate::assert_not_frozen(env, array)?;
    }
    Ok(result.value())
}

// Decimal text for any i64, including values outside the fixnum range.
fn integer_text(number: i64) -> RubyResult<Value> {
    let mut digits = [0u8; 20];
    let mut count: usize = 0;
    let mut magnitude = number.unsigned_abs();
    loop {
        if let Some(slot) = digits.get_mut(count) {
            *slot = b'0'.wrapping_add((magnitude % 10) as u8);
        }
        count = count.wrapping_add(1);
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    let mut text = crate::byte_buffer::Bytes::new();
    if number < 0 {
        text.push(b'-');
    }
    while count > 0 {
        count = count.wrapping_sub(1);
        text.push(digits.get(count).copied().unwrap_or(b'0'));
    }
    crate::string_object::string_from_bytes(text.data, text.length, unsafe { crate::string_object::nat_rust_ascii_encoding() })
}

fn index_error(env: *mut c_void, parts: &[Value]) -> RubyResult<Value> {
    let message = crate::format_start(c"")?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let text = crate::send_with_arguments(env, part, c"to_s", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[text])?;
        index = index.wrapping_add(1);
    }
    let class = crate::top_level_constant(env, c"IndexError")?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

fn insert_values(env: *mut c_void, array: Value, index: i64, args: &crate::rust_method::MethodArgs, skip: usize) -> RubyResult<Value> {
    use crate::array_storage::AssignmentResult;
    extern "C" {
        fn malloc(size: usize) -> *mut c_void;
        fn free(pointer: *mut c_void);
    }
    let count = args.len().saturating_sub(skip);
    if count == 0 {
        return Ok(array);
    }
    // The values stay live in the argument frame while this copy is in use.
    let values = unsafe { malloc(count.wrapping_mul(8)) }.cast::<Value>();
    let mut position = 0;
    while position < count {
        unsafe { values.wrapping_add(position).write(args.get(skip.wrapping_add(position))) };
        position = position.wrapping_add(1);
    }
    let frozen = crate::object::value_is_frozen(array);
    let (status, length) = array_of(env, array)?.with(|storage| {
        let length = storage.len();
        (unsafe { storage.insert_values(index, values, count, frozen) }, length)
    });
    unsafe { free(values.cast()) };
    match status {
        AssignmentResult::Ok => Ok(array),
        AssignmentResult::StartOutOfRange => {
            let minimum = Value::from_fixnum((length as i64).wrapping_add(1));
            let parts = [
                crate::format_start(c"index ")?,
                integer_text(index)?,
                crate::format_start(c" too small for array; minimum: -")?,
                minimum,
            ];
            index_error(env, &parts)
        }
        AssignmentResult::IndexTooLarge => {
            let parts = [crate::format_start(c"index ")?, integer_text(index)?, crate::format_start(c" too big")?];
            index_error(env, &parts)
        }
        AssignmentResult::ArrayTooLarge => crate::integer_methods::integer_error(env, c"ArgumentError", c"array size too big"),
        AssignmentResult::NegativeLength => crate::integer_methods::integer_error(env, c"IndexError", c"negative length"),
        AssignmentResult::Frozen => {
            crate::assert_not_frozen(env, array)?;
            Ok(array)
        }
    }
}

crate::rust_method::rust_method!(nat_rust_array_first, |env, array, args, _, _| {
    if args.len() == 0 {
        let _lock = crate::gc::GcLock::new();
        return Ok(array_of(env, array)?.at(0));
    }
    let count = array_count(env, args.get(0), c"negative array size")?;
    copy_portion(env, array, count, PORTION_FIRST)
});
crate::rust_method::rust_method!(nat_rust_array_last, |env, array, args, _, _| {
    if args.len() == 0 {
        let _lock = crate::gc::GcLock::new();
        return Ok(array_of(env, array)?.at(-1));
    }
    let count = array_count(env, args.get(0), c"negative array size")?;
    copy_portion(env, array, count, PORTION_LAST)
});
crate::rust_method::rust_method!(nat_rust_array_drop, |env, array, args, _, _| {
    let count = array_count(env, args.get(0), c"attempt to drop negative size")?;
    copy_portion(env, array, count, PORTION_DROP)
});
crate::rust_method::rust_method!(nat_rust_array_pop, |env, array, args, _, _| take_end(env, array, &args, false));
crate::rust_method::rust_method!(nat_rust_array_shift, |env, array, args, _, _| take_end(env, array, &args, true));
crate::rust_method::rust_method!(nat_rust_array_push, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    insert_values(env, array, -1, &args, 0)
});
crate::rust_method::rust_method!(nat_rust_array_unshift, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    insert_values(env, array, 0, &args, 0)
});
crate::rust_method::rust_method!(nat_rust_array_insert, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let index = native_index(env, args.get(0))?;
    insert_values(env, array, index, &args, 1)
});
crate::rust_method::rust_method!(nat_rust_array_delete_at, |env, array, args, _, _| {
    let index = native_index(env, args.get(0))?;
    take_at(env, array, index)
});
crate::rust_method::rust_method!(nat_rust_array_at, |env, array, args, _, _| {
    let index = native_index(env, args.get(0))?;
    Ok(array_of(env, array)?.at(index))
});
crate::rust_method::rust_method!(nat_rust_array_compact, |env, array, _, _, _| {
    let (result, ()) = array_of(env, array)?.derive(|source, result| source.copy_non_nil_to(result))?;
    Ok(result.value())
});
crate::rust_method::rust_method!(nat_rust_array_compact_bang, |env, array, _, _, _| {
    crate::assert_not_frozen(env, array)?;
    Ok(if array_of(env, array)?.compact() { array } else { Value::NIL })
});
crate::rust_method::rust_method!(nat_rust_array_rotate, |env, array, args, _, _| {
    let count = if args.len() > 0 { native_index(env, args.get(0))? } else { 1 };
    let copy = array_of(env, array)?.copy()?;
    copy.rotate(count);
    Ok(copy.value())
});
crate::rust_method::rust_method!(nat_rust_array_rotate_bang, |env, array, args, _, _| {
    let count = if args.len() > 0 { native_index(env, args.get(0))? } else { 1 };
    crate::assert_not_frozen(env, array)?;
    array_of(env, array)?.rotate(count);
    Ok(array)
});

fn is_array(value: Value) -> bool {
    let object_type = crate::object::type_of(value);
    object_type == crate::object::ARRAY
}

fn find_index_method(env: *mut c_void, array: Value, args: &crate::rust_method::MethodArgs, block: *mut c_void, reverse: bool) -> RubyResult<Value> {
    if args.len() == 0 && block.is_null() {
        let name = if reverse { c"rindex" } else { c"index" };
        let method = crate::value::intern_method_name(name)?;
        return crate::send_with_arguments(env, array, c"enum_for", &[method]);
    }
    if args.len() > 0 && !block.is_null() {
        let message = crate::format_start(c"given block not used")?;
        extern "C" {
            fn nat_rust_env_warn_message(env: *mut c_void, message: Value, payload: *mut u64) -> Status;
        }
        let mut detail = 0;
        let status = unsafe { nat_rust_env_warn_message(env, message, &mut detail) };
        crate::read_outcome(status, detail)?;
    }
    let handle = array_of(env, array)?;
    let needle = if args.len() > 0 { Some(args.get(0)) } else { None };
    let mut block = unsafe { Block::new(env, block) };
    find_index(&handle, &mut block, needle, reverse)
}

fn equal_arrays(env: *mut c_void, left: Value, right: Value, strict: bool) -> RubyResult<bool> {
    let (left, right) = (array_of(env, left)?, array_of(env, right)?);
    array_compare_equal(env, &left, &right, recursion_slot(), strict)
}

crate::rust_method::rust_method!(nat_rust_array_add, |env, array, args, _, _| {
    let other = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::Array)?;
    let (result, copied) = array_of(env, array)?.concatenated(array_of(env, other)?)?;
    if !copied {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"array size too big");
    }
    Ok(result.value())
});
crate::rust_method::rust_method!(nat_rust_array_reverse, |env, array, _, _, _| {
    let copy = array_of(env, array)?.copy()?;
    copy.reverse();
    Ok(copy.value())
});
crate::rust_method::rust_method!(nat_rust_array_reverse_bang, |env, array, _, _, _| {
    crate::assert_not_frozen(env, array)?;
    array_of(env, array)?.reverse();
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_clear, |env, array, _, _, _| {
    crate::assert_not_frozen(env, array)?;
    let _lock = crate::gc::GcLock::new();
    array_of(env, array)?.resize(0, Value::NIL);
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_index, |env, array, args, _, block| find_index_method(env, array, &args, block, false));
crate::rust_method::rust_method!(nat_rust_array_rindex, |env, array, args, _, block| find_index_method(env, array, &args, block, true));
crate::rust_method::rust_method!(nat_rust_array_include_p, |env, array, args, _, _| {
    let handle = array_of(env, array)?;
    let needle = args.get(0);
    let mut block = unsafe { Block::new(env, core::ptr::null_mut()) };
    let found = find_index(&handle, &mut block, Some(needle), false)?;
    Ok(Value::from_bool(!found.is_nil()))
});
crate::rust_method::rust_method!(nat_rust_array_eql, |env, array, args, _, _| {
    let other = args.get(0);
    if other.to_bits() == array.to_bits() {
        return Ok(Value::from_bool(true));
    }
    if !is_array(other) {
        return Ok(Value::from_bool(false));
    }
    equal_arrays(env, array, other, true).map(Value::from_bool)
});
crate::rust_method::rust_method!(nat_rust_array_eq, |env, array, args, _, _| {
    let other = args.get(0);
    if other.to_bits() == array.to_bits() {
        return Ok(Value::from_bool(true));
    }
    if !is_array(other) {
        let to_ary = crate::value::intern_method_name(c"to_ary")?;
        let responds = crate::send_with_arguments(env, other, c"respond_to?", &[to_ary])?.is_truthy();
        return Ok(Value::from_bool(responds && crate::send_with_arguments(env, other, c"==", &[array])?.is_truthy()));
    }
    equal_arrays(env, array, other, false).map(Value::from_bool)
});
crate::rust_method::rust_method!(nat_rust_array_empty_p, |env, array, _, _, _| Ok(Value::from_bool(array_of(env, array)?.len() == 0)));
crate::rust_method::rust_method!(nat_rust_array_length, |env, array, _, _, _| Ok(Value::from_fixnum(array_of(env, array)?.len() as i64)));
crate::rust_method::rust_method!(nat_rust_array_self, |_, array, _, _, _| Ok(array));
crate::rust_method::rust_method!(nat_rust_array_to_a, |env, array, _, _, _| {
    let array_class = crate::top_level_constant(env, c"Array")?;
    let class = crate::send_with_arguments(env, array, c"class", &[])?;
    if class.to_bits() == array_class.to_bits() {
        return Ok(array);
    }
    let copy = array_of(env, array)?.copy()?;
    Ok(copy.value())
});

fn to_ary(env: *mut c_void, value: Value) -> RubyResult<Value> {
    crate::value::coerce_value(env, value, crate::value::ValueConversion::Array)
}

fn duplicate(env: *mut c_void, array: Value) -> RubyResult<Value> {
    Ok(array_of(env, array)?.copy()?.value())
}

fn staged_array(count: usize) -> RubyResult<ArrayHandle> {
    Ok(ArrayHandle::create(count)?.0)
}

crate::rust_method::rust_method!(nat_rust_array_ltlt, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let _lock = crate::gc::GcLock::new();
    { array_of(env, array)?.push(args.get(0)) };
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_sub, |env, array, args, _, _| {
    let other = to_ary(env, args.get(0))?;
    let right = array_of(env, other)?;
    if right.len() == 0 {
        return duplicate(env, array);
    }
    let receiver = array_of(env, array)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    difference(&receiver, Some(&right), None, core::ptr::null(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_difference_method, |env, array, args, _, _| {
    if args.len() == 0 {
        return duplicate(env, array);
    }
    let staged = staged_array(args.len())?;
    let receiver = array_of(env, array)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    difference(&receiver, None, Some(&staged), args.frame(), args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_and, |env, array, args, _, _| {
    let right = array_of(env, to_ary(env, args.get(0))?)?;
    let receiver = array_of(env, array)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    intersection(&receiver, Some(&right), core::ptr::null(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_intersection_method, |env, array, args, _, _| {
    let copy = duplicate(env, array)?;
    if args.len() == 0 {
        return Ok(copy);
    }
    let receiver = array_of(env, copy)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    intersection(&receiver, None, args.frame(), args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_or, |env, array, args, _, _| {
    let right = array_of(env, to_ary(env, args.get(0))?)?;
    let receiver = array_of(env, array)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    union(&receiver, Some(&right), None, core::ptr::null(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_union_method, |env, array, args, _, _| {
    let receiver = array_of(env, array)?;
    let mut call_block = unsafe { Block::new(env, core::ptr::null_mut()) };
    if args.len() == 0 {
        return union(&receiver, None, None, core::ptr::null(), 0, &mut call_block);
    }
    let staged = staged_array(args.len())?;
    union(&receiver, None, Some(&staged), args.frame(), args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_sort_method, |env, array, _, _, block| {
    let copy = array_of(env, array)?.copy()?;
    let mut block = unsafe { Block::new(env, block) };
    { sort_range(&copy, None, &mut block, 0, copy.len())? };
    Ok(copy.value())
});

fn module_inspect(value: Value) -> RubyResult<Value> {
    extern "C" {
        fn nat_rust_module_inspect_string(module: Value, payload: *mut u64) -> Status;
    }
    array_outcome(|p| unsafe { nat_rust_module_inspect_string(crate::object::real_class(value), p) })
}

pub(crate) fn try_convert_array(env: *mut c_void, value: Value) -> RubyResult<Value> {
    if is_array(value) {
        return Ok(value);
    }
    if !crate::responds_to(env, value, c"to_ary")? {
        return Ok(Value::NIL);
    }
    let conversion = crate::send_with_arguments(env, value, c"to_ary", &[])?;
    if is_array(conversion) || conversion.is_nil() {
        return Ok(conversion);
    }
    let original = module_inspect(value)?;
    let parts = [
        crate::format_start(c"can't convert ")?,
        original,
        crate::format_start(c" to Array (")?,
        original,
        crate::format_start(c"#to_ary gives ")?,
        module_inspect(conversion)?,
        crate::format_start(c")")?,
    ];
    let message = crate::format_start(c"")?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        crate::send_with_arguments(env, message, c"<<", &[part])?;
        index = index.wrapping_add(1);
    }
    let class = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

fn replace_storage(env: *mut c_void, array: Value, source: &ArrayHandle) -> RubyResult<()> {
    crate::assert_not_frozen(env, array)?;
    array_of(env, array)?.move_from(*source);
    Ok(())
}

fn unique_values(env: *mut c_void, array: Value, block: *mut c_void) -> RubyResult<Option<Value>> {
    let hash = crate::hash_object::new_hash()?;
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    let changed = collect_unique(&handle, &mut block, hash.to_bits() as *mut c_void)? != handle.len();
    let values = crate::hash_object::entries_method(env, hash, false)?;
    Ok(if changed { Some(values) } else { None })
}

crate::rust_method::rust_method!(nat_rust_array_try_convert_method, |env, _, args, _, _| try_convert_array(env, args.get(0)));
crate::rust_method::rust_method!(nat_rust_array_cmp, |env, array, args, _, _| {
    let converted = try_convert_array(env, args.get(0))?;
    if converted.is_nil() {
        return Ok(converted);
    }
    if converted.to_bits() == array.to_bits() {
        return Ok(Value::from_fixnum(0));
    }
    let (left, right) = (array_of(env, array)?, array_of(env, converted)?);
    array_compare_order(env, &left, &right, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_array_concat_method, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let count = args.len();
    if count == 0 {
        return Ok(array);
    }
    let destination = if count == 1 { array } else { new_array()?.1 };
    let receiver = array.to_bits() as *mut c_void;
    let target = destination.to_bits() as *mut c_void;
    concat(env, receiver, target, args.frame(), count)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_multiply, |env, array, args, _, _| {
    let factor = args.get(0);
    let separator = crate::string_object::try_convert_string(env, factor)?;
    if !separator.is_nil() {
        let handle = array_of(env, array)?;
        return unsafe { join(env, &handle, separator, recursion_slot()) };
    }
    let times = array_count(env, factor, c"negative argument")?;
    let (result, repeated) = array_of(env, array)?.derive(|source, result| result.repeat_from(source, times))?;
    if !repeated {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"argument too big");
    }
    Ok(result.value())
});
crate::rust_method::rust_method!(nat_rust_array_initialize_copy, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let source = to_ary(env, args.get(0))?;
    let _lock = crate::gc::GcLock::new();
    array_of(env, array)?.replace_with(array_of(env, source)?);
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_sort_bang, |env, array, _, _, block| {
    crate::assert_not_frozen(env, array)?;
    if array_of(env, array)?.len() < 2 {
        return Ok(array);
    }
    let sorted = array_of(env, array)?.copy()?;
    let mut block = unsafe { Block::new(env, block) };
    { sort_range(&sorted, None, &mut block, 0, sorted.len())? };
    replace_storage(env, array, &sorted)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_uniq_method, |env, array, _, _, block| {
    if array_of(env, array)?.len() < 2 {
        return duplicate(env, array);
    }
    let values = unique_values(env, array, block)?;
    match values {
        Some(values) => Ok(values),
        None => duplicate(env, array),
    }
});
crate::rust_method::rust_method!(nat_rust_array_uniq_bang, |env, array, _, _, block| {
    crate::assert_not_frozen(env, array)?;
    if array_of(env, array)?.len() < 2 {
        return Ok(Value::NIL);
    }
    let Some(values) = unique_values(env, array, block)? else { return Ok(Value::NIL) };
    replace_storage(env, array, &array_of(env, values)?)?;
    Ok(array)
});

fn extract_slice(env: *mut c_void, array: Value, start: i64, end: i64, end_kind: u8, remove: bool) -> RubyResult<Value> {
    use crate::array_storage::{slice_bounds, SliceResult};
    let source = array_of(env, array)?;
    let bounds = match slice_bounds(source.len(), start, end, end_kind, remove) {
        Ok(bounds) => bounds,
        Err(SliceResult::Overflow) => return crate::integer_methods::integer_error(env, c"ArgumentError", c"array size too big"),
        Err(_) => return Ok(Value::NIL),
    };
    if remove && bounds.count != 0 {
        crate::assert_not_frozen(env, array)?;
    }
    let (result, ()) = source.derive_mut(|source, result| {
        result.append_from(Some(source), bounds.start, bounds.count);
        if remove {
            source.erase(bounds.start, bounds.start.wrapping_add(bounds.count));
        }
    })?;
    Ok(result.value())
}

fn slice_sequence(env: *mut c_void, array: Value, sequence: Value) -> RubyResult<Value> {
    use crate::array_storage::SequenceSliceResult;
    let fields = crate::arithmetic_sequence_object::fields(sequence);
    let step = native_index(env, fields.step)?;
    let convert = |value: Value| -> RubyResult<i64> { if value.is_nil() { Ok(0) } else { native_index(env, value) } };
    let (begin, end) = if step < 0 {
        let end = convert(fields.end)?;
        (convert(fields.begin)?, end)
    } else {
        let begin = convert(fields.begin)?;
        (begin, convert(fields.end)?)
    };
    let begin = (!fields.begin.is_nil()).then_some(begin);
    let end = (!fields.end.is_nil()).then_some(end);
    let (result, status) = array_of(env, array)?.derive(|source, result| source.copy_sequence_to(result, begin, end, step, fields.exclusive))?;
    match status {
        SequenceSliceResult::Valid => Ok(result.value()),
        SequenceSliceResult::Invalid => Ok(Value::NIL),
        SequenceSliceResult::ZeroStep => crate::integer_methods::integer_error(env, c"ArgumentError", c"slice step cannot be zero"),
        SequenceSliceResult::OutOfRange => {
            let inspected = crate::send_with_arguments(env, sequence, c"inspect", &[])?;
            let message = crate::send_with_arguments(env, inspected, c"+", &[crate::format_start(c" out of range")?])?;
            let error = crate::top_level_constant(env, c"RangeError")?;
            let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
            unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
        }
    }
}

pub(crate) fn slice_array(env: *mut c_void, array: Value, index: Value, length: Option<Value>, remove: bool) -> RubyResult<Value> {
    const LENGTH: u8 = 0;
    const INCLUSIVE: u8 = 1;
    const EXCLUSIVE: u8 = 2;
    if let Some(length) = length {
        let start = native_index(env, index)?;
        let count = native_index(env, length)?;
        return extract_slice(env, array, start, count, LENGTH, remove);
    }
    if let Some((begin, end, exclusive)) = crate::range_object::range_endpoints(index) {
        let start = if begin.is_nil() { 0 } else { native_index(env, begin)? };
        let stop = if end.is_nil() { array_of(env, array)?.len() as i64 } else { native_index(env, end)? };
        return extract_slice(env, array, start, stop, if exclusive { EXCLUSIVE } else { INCLUSIVE }, remove);
    }
    if !remove && crate::object::type_of(index) == crate::object::ARITHMETIC_SEQUENCE {
        return slice_sequence(env, array, index);
    }
    let offset = native_index(env, index)?;
    if !remove {
        return Ok(array_of(env, array)?.at(offset));
    }
    take_at(env, array, offset)
}

crate::rust_method::rust_method!(nat_rust_array_ref, |env, array, args, _, _| {
    let length = if args.len() > 1 { Some(args.get(1)) } else { None };
    slice_array(env, array, args.get(0), length, false)
});
crate::rust_method::rust_method!(nat_rust_array_slice_bang, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let length = if args.len() > 1 { Some(args.get(1)) } else { None };
    slice_array(env, array, args.get(0), length, true)
});

crate::rust_method::rust_method!(nat_rust_array_fill_method, |env, array, args, _, block| {
    let count = args.len();
    if !block.is_null() && count > 2 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"wrong number of arguments (given 3, expected 0..2)");
    }
    if block.is_null() && count == 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"wrong number of arguments (given 0, expected 1..3)");
    }
    let argument = |index: usize| if index < count { Some(args.get(index)) } else { None };
    let (object, start, length) = if block.is_null() { (argument(0), argument(1), argument(2)) } else { (None, argument(0), argument(1)) };
    let handle = array_of(env, array)?;
    let mut block = unsafe { Block::new(env, block) };
    fill(&handle, &mut block, object.unwrap_or(Value::NIL), start.unwrap_or(Value::NIL), length.unwrap_or(Value::NIL), length.is_none())?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_initialize_method, |env, array, args, _, block| {
    crate::assert_not_frozen(env, array)?;
    let handle = array_of(env, array)?;
    let size = if args.len() > 0 { Some(args.get(0)) } else { None };
    let default = if args.len() > 1 { Some(args.get(1)) } else { None };
    let mut block = unsafe { Block::new(env, block) };
    initialize(&handle, &mut block, size, default)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_sort_by_bang, |env, array, _, _, block| {
    if block.is_null() {
        return array_enumerator(env, array.to_bits() as *mut c_void, c"sort_by!", true);
    }
    crate::assert_not_frozen(env, array)?;
    let count = array_of(env, array)?.len();
    if count < 2 {
        return Ok(array);
    }
    let (_, values) = ArrayHandle::create(count)?;
    let (_, keys) = ArrayHandle::create(count)?;
    let (receiver, sorted, cached) = (array_of(env, array)?, array_of(env, values)?, array_of(env, keys)?);
    let mut block = unsafe { Block::new(env, block) };
    sort_by(&receiver, &sorted, &cached, &mut block)?;
    replace_storage(env, array, &sorted)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_square_new, |_, class, args, _, _| {
    let handle = Gc::<ArrayObject>::allocate(class, 0)?;
    let result = handle.value();
    let _lock = crate::gc::GcLock::new();
    let mut index = 0;
    while index < args.len() {
        handle.push(args.get(index));
        index = index.wrapping_add(1);
    }
    Ok(result)
});

fn check_assignment(
    env: *mut c_void, array: Value, status: crate::array_storage::AssignmentResult, index: i64, width: i64, minimum: usize, ) -> RubyResult<()> {
    use crate::array_storage::AssignmentResult;
    match status {
        AssignmentResult::Ok => Ok(()),
        AssignmentResult::NegativeLength => {
            let parts = [crate::format_start(c"negative length (")?, integer_text(width)?, crate::format_start(c")")?];
            index_error(env, &parts).map(|_| ())
        }
        AssignmentResult::StartOutOfRange => {
            let parts = [
                crate::format_start(c"index ")?,
                integer_text(index)?,
                crate::format_start(c" too small for array; minimum: -")?,
                Value::from_fixnum(minimum as i64),
            ];
            index_error(env, &parts).map(|_| ())
        }
        AssignmentResult::IndexTooLarge => {
            let parts = [crate::format_start(c"index ")?, integer_text(index)?, crate::format_start(c" too big")?];
            index_error(env, &parts).map(|_| ())
        }
        AssignmentResult::ArrayTooLarge => crate::integer_methods::integer_error(env, c"ArgumentError", c"array size too big"),
        AssignmentResult::Frozen => crate::assert_not_frozen(env, array),
    }
}

crate::rust_method::rust_method!(nat_rust_array_refeq, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let index = args.get(0);
    let has_replacement = args.len() == 3;
    let value = if has_replacement { args.get(2) } else { args.get(1) };
    let mut splice = has_replacement;
    let mut width: i64 = 1;
    let start: i64;
    let range = if splice { None } else { crate::range_object::range_endpoints(index) };
    if let Some((begin, end, exclusive)) = range {
        let size = array_of(env, array)?.len();
        let offset = if begin.is_nil() { 0 } else { native_index(env, begin)? };
        let stop = if end.is_nil() { -1 } else { native_index(env, end)? };
        let Some((resolved, range_width)) = crate::array_storage::assignment_range(size, offset, stop, end.is_nil() || !exclusive) else {
            let inspected = crate::send_with_arguments(env, index, c"inspect", &[])?;
            let message = crate::send_with_arguments(env, inspected, c"+", &[crate::format_start(c" out of range")?])?;
            let error = crate::top_level_constant(env, c"RangeError")?;
            let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
            return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
        };
        start = resolved;
        width = range_width;
        splice = true;
    } else {
        start = native_index(env, index)?;
        if splice {
            width = native_index(env, args.get(1))?;
        }
    }
    let converted = if splice { try_convert_array(env, value)? } else { Value::NIL };
    let replacement = if converted.is_nil() { None } else { Some(array_of(env, converted)?) };
    let frozen = crate::object::value_is_frozen(array);
    let (status, length) = array_of(env, array)?.splice(start, width, replacement, value, frozen);
    check_assignment(env, array, status, start, width, length)?;
    Ok(value)
});

fn flatten_depth(env: *mut c_void, args: &crate::rust_method::MethodArgs) -> RubyResult<i32> {
    if args.len() == 0 || args.get(0).is_nil() {
        return Ok(-1);
    }
    let depth = native_index(env, args.get(0))?;
    if depth > i32::MAX as i64 || depth < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'int'");
    }
    Ok(depth as i32)
}

fn flatten_into(env: *mut c_void, depth: i32, source: Value, destination: Value) -> RubyResult<bool> {
    let (_, stack) = ArrayHandle::create(0)?;
    let (_, path) = ArrayHandle::create(0)?;
    let (source, destination, stack, path) = (array_of(env, source)?, array_of(env, destination)?, array_of(env, stack)?, array_of(env, path)?);
    let block = unsafe { Block::new(env, core::ptr::null_mut()) };
    let path_pointer = (&path as *const ArrayHandle).cast_mut().cast::<c_void>();
    Ok(flatten(&source, &destination, &stack, path_pointer, depth, &block)? != 0)
}

crate::rust_method::rust_method!(nat_rust_array_flatten_method, |env, array, args, _, _| {
    let depth = flatten_depth(env, &args)?;
    if depth == 0 {
        return duplicate(env, array);
    }
    let (_, result) = new_array()?;
    if flatten_into(env, depth, array, result)? {
        return Ok(result);
    }
    duplicate(env, array)
});
crate::rust_method::rust_method!(nat_rust_array_flatten_bang, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    let depth = flatten_depth(env, &args)?;
    if depth == 0 {
        return Ok(Value::NIL);
    }
    let (_, result) = new_array()?;
    if !flatten_into(env, depth, array, result)? {
        return Ok(Value::NIL);
    }
    replace_storage(env, array, &array_of(env, result)?)?;
    Ok(array)
});

fn call_enumerable(env: *mut c_void, array: Value, name: &core::ffi::CStr, args: *const c_void, block: *mut c_void) -> RubyResult<Value> {
    let enumerable = crate::top_level_constant(env, c"Enumerable")?;
    let symbol = crate::value::intern_method_name(name)?;
    let (mut method, mut visibility) = (core::ptr::null(), 0u32);
    unsafe { crate::module_object::nat_rust_module_lookup_method(enumerable, symbol, &mut method, &mut visibility) };
    array_outcome(|p| unsafe { crate::method::nat_rust_invoke_bound_method(env, array, method, args.cast_mut(), block, p) })
}

fn call_enumerable_predicate(env: *mut c_void, array: Value, name: &core::ffi::CStr, args: &crate::rust_method::MethodArgs, block: *mut c_void) -> RubyResult<Value> {
    let pattern = args.len() > 0 && crate::object::type_of(args.get(0)) == crate::object::REGEXP;
    let result = call_enumerable(env, array, name, args.frame(), block)?;
    if pattern {
        unsafe { crate::env::nat_rust_env_propagate_last_match(env) };
    }
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_array_any_p, |env, array, args, _, block| call_enumerable_predicate(env, array, c"any?", &args, block));
crate::rust_method::rust_method!(nat_rust_array_none_p, |env, array, args, _, block| call_enumerable_predicate(env, array, c"none?", &args, block));
crate::rust_method::rust_method!(nat_rust_array_one_p, |env, array, args, _, block| call_enumerable_predicate(env, array, c"one?", &args, block));
crate::rust_method::rust_method!(nat_rust_array_cycle, |env, array, args, _, block| call_enumerable(env, array, c"cycle", args.frame(), block));
crate::rust_method::rust_method!(nat_rust_array_sum, |env, array, args, _, block| call_enumerable(env, array, c"sum", args.frame(), block));
crate::rust_method::rust_method!(nat_rust_array_to_h, |env, array, args, _, block| call_enumerable(env, array, c"to_h", args.frame(), block));
crate::rust_method::rust_method!(nat_rust_array_zip, |env, array, args, _, block| call_enumerable(env, array, c"zip", args.frame(), block));

unsafe fn array_initialize_size_error(env: *mut c_void, negative: bool, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(if negative { b"negative array size" } else { b"array size too big" })]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn array_values_range_error(env: *mut c_void, args: *const c_void, index: usize, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RangeError", &[Part::Inspect(unsafe { crate::args::nat_rust_argument_value(args, index) }), Part::Text(b" out of range")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_fill_range_error(env: *mut c_void, range: Value, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RangeError", &[Part::Inspect(range), Part::Text(b" out of range")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_join_recursive(env: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"recursive array join")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_fetch_error(env: *mut c_void, index: i64, size: usize, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"IndexError", &[Part::Text(b"index "), Part::Integer(index), Part::Text(b" outside of array bounds: "), Part::Integer((size as i64).wrapping_neg()), Part::Text(b"..."), Part::Integer(size as i64)]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_extreme_count_error(env: *mut c_void, count: i64, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"negative size ("), Part::Integer(count), Part::Text(b")")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_product_size_error(env: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RangeError", &[Part::Text(b"too big to product")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn array_flatten_recursive_error(env: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"tried to flatten recursive array")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

fn array_enumerator(env: *mut c_void, array: *mut c_void, name: &CStr, sized: bool) -> RubyResult<Value> {
    let size = if sized { Some(array_size_block as crate::block::NativeBlockBody) } else { None };
    crate::block::sized_enumerator(env, Value::from_bits(array as u64), name, &[], size, Value::NIL)
}

unsafe extern "C" fn array_size_block(_: *mut c_void, array: Value, _: Value, payload: *mut u64) -> Status {
    let length = ArrayHandle::from_value(array).map_or(0, |handle| handle.len());
    unsafe { payload.write(Value::from_nonnegative_fixnum(length).to_bits()) };
    Status::Ok
}

// Appends one joined element, converted with to_str, after checking its
// encoding against what's been joined so far.
unsafe fn nat_rust_array_join_append(env: *mut c_void, output: Value, item: Value, first: bool, payload: *mut u64) -> Status {
    let outcome = (|| {
        let element = crate::value::coerce_value(env, item, crate::value::ValueConversion::String)?;
        let (string, element) = (output.to_bits() as *mut c_void, element.to_bits() as *mut c_void);
        if first {
            crate::string_object::set_encoding(string, unsafe { crate::string_object::string_encoding(element) });
        } else {
            let mut detail = 0;
            let status = unsafe { crate::string_object::nat_rust_compatible_string_encoding(env, string, element, &mut detail) };
            let encoding = read_outcome(status, detail)? as *mut c_void;
            crate::string_object::set_encoding(string, encoding);
        }
        unsafe {
            crate::string_object::append_bytes(
                string, crate::string_object::string_bytes_address(element), crate::string_object::string_length_at(element),
            )?
        };
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

// How Array#inspect shows an element: inspect, or to_s when inspect doesn't
// give a String, or a #<Class:0x...> fallback.
unsafe fn nat_rust_array_inspect_item(env: *mut c_void, item: Value, payload: *mut u64) -> Status {
    let outcome = (|| {
        let mut rendered = crate::send_with_arguments(env, item, c"inspect", &[])?;
        if !crate::object::is_string(rendered) && crate::responds_to(env, rendered, c"to_s")? {
            rendered = crate::send_with_arguments(env, item, c"to_s", &[])?;
        }
        if !crate::object::is_string(rendered) {
            return crate::kernel_module::default_inspect(env, rendered);
        }
        Ok(rendered)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Array.new(size) { } with a size and a default warns when verbose.
unsafe fn nat_rust_array_warn_unused_initialize_block(env: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::errors::verbose_warn(env, &[crate::errors::Part::Text(b"given block not used")]).map(|_| 0);
    unsafe { write_outcome(outcome, payload) }
}

/// The two elements of a two-element Array, or None for anything else.
pub(crate) fn pair_elements(value: Value) -> Option<(Value, Value)> {
    if !is_array(value) {
        return None;
    }
    let array = Gc::<ArrayObject>::from_value(value)?;
    array.with(|storage| {
        if storage.len() != 2 {
            return None;
        }
        Some((storage.get(0)?, storage.get(1)?))
    })
}
