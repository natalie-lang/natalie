use crate::array_storage::{range_width, resolve_index, ArrayStorage as RuntimeArrayStorage, MAX_CAPACITY};

type ArrayStorage = RuntimeArrayStorage<4>;
use crate::bsearch;
use crate::env::ExceptionScope;
use crate::object::Gc;
use crate::value::{call_optional_conversion, conversion_error, ConversionError};
use crate::{
    append_hash, box_hash, compare_elements, elements_equal, hash_as_i64, read_value_outcome, value_hash, with_comparison, with_hashing,
    with_inspection, with_joining, Block, Comparison, RubyExit, RubyResult, Status, Value, ORDERED_HASH_SEED,
};
use core::ffi::{c_void, CStr};

const SMALL_ARRAY_LEN: usize = 16;

fn flatten_child(block: &Block, item: Value) -> RubyResult<Option<Gc<ArrayObject>>> {
    let array = try_convert_array(block.env, item)?;
    Ok(Gc::<ArrayObject>::from_value(array))
}

// The path holds the arrays on the current descent so recursion is caught.
fn mark_flatten_path(block: &Block, path: &Gc<ArrayObject>, array: &Gc<ArrayObject>, enter: bool) -> RubyResult<bool> {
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

fn push_flatten_frame(block: &Block, stack: &Gc<ArrayObject>, array: &Gc<ArrayObject>, next: usize) -> RubyResult<()> {
    stack.store(block, stack.len(), array.value())?;
    stack.store(block, stack.len(), Value::from_nonnegative_fixnum(next))
}

fn flatten(
    source: &Gc<ArrayObject>,
    result: &Gc<ArrayObject>,
    stack: &Gc<ArrayObject>,
    path: &Gc<ArrayObject>,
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
            let child = if depth < 0 || (stack.len() >> 1) < depth as usize { flatten_child(block, item)? } else { None };
            if let Some(child) = child {
                if depth < 0 && !mark_flatten_path(block, path, &child, true)? {
                    return array_flatten_recursive_error(block.env);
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
        let Some(parent) = stack.get(parent_slot).and_then(Gc::<ArrayObject>::from_value) else {
            return Ok(1);
        };
        index = stack.get(parent_slot.wrapping_add(1)).and_then(Value::as_fixnum).unwrap_or(0) as usize;
        current = parent;
        stack.erase_range(block, parent_slot, length)?;
    }
}

fn contains_eql(array: &Gc<ArrayObject>, block: &Block, item: Value) -> RubyResult<bool> {
    let mut index = 0;
    while let Some(candidate) = array.get(index) {
        if elements_equal(block.env, item, candidate, Comparison::Eql)? {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

fn stage_operand(staged: &Gc<ArrayObject>, args: crate::rust_method::MethodArgs, index: usize, block: &Block) -> RubyResult<usize> {
    let operand = args.get(index);
    let source = crate::value::coerce_value(block.env, operand, crate::value::ValueConversion::Array)?;
    let _lock = crate::gc::GcLock::new();
    staged.push(source);
    Ok(array_of(block.env, source)?.len())
}

fn product_size_error(block: &Block) -> RubyResult<Value> {
    array_product_size_error(block.env)
}

fn product(receiver: Value, args: crate::rust_method::MethodArgs, count: usize, block: &Block) -> RubyResult<Value> {
    let (operands, operand_array) = Gc::<ArrayObject>::create(count.wrapping_add(1))?;
    // The collector recognizes object pointers, including values on the
    // argument stack. Optimized code can keep only an Array's storage pointer.
    let _operand_root = crate::args::Args::push_values(&[operand_array], false)?;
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
        let Some(operand) = operands.get(index).and_then(Gc::<ArrayObject>::from_value) else {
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

    let (rows, result) = Gc::<ArrayObject>::create(combinations)?;
    let _rows_root = crate::args::Args::push_values(&[result], false)?;
    let mut iteration = 0;
    while iteration < combinations {
        let (row, row_value) = Gc::<ArrayObject>::create(width)?;
        let mut remaining = iteration;
        let mut stride = combinations;
        let mut column = 0;
        while column < width {
            let Some(operand) = operands.get(column).and_then(Gc::<ArrayObject>::from_value) else {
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
    if block.block.is_none() {
        return Ok(result);
    }
    each(&rows, block)?;
    Ok(receiver)
}

fn append_union_operand(operand: &Gc<ArrayObject>, result: Option<&Gc<ArrayObject>>, block: &Block, hash: *mut c_void) -> RubyResult<()> {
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
    receiver: &Gc<ArrayObject>,
    other: Option<&Gc<ArrayObject>>,
    staged: Option<&Gc<ArrayObject>>,
    args: crate::rust_method::MethodArgs,
    count: usize,
    block: &Block,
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
        let (result, owner) = Gc::<ArrayObject>::create(10)?;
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
        while let Some(operand) = staged.get(index).and_then(Gc::<ArrayObject>::from_value) {
            append_union_operand(&operand, result.as_ref(), block, hash)?;
            index = index.wrapping_add(1);
        }
    }

    if small {
        return Ok(owner);
    }
    crate::hash_object::entries_method(block.env, Value::from_bits(hash as u64), false)
}

fn build_set(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<Value> {
    let hash = crate::hash_object::create_hash()?;
    collect_unique(array, block, hash.to_bits() as *mut c_void)?;
    Ok(hash)
}

fn lookup_set(hash: Value, block: &Block, item: Value, remove: bool) -> RubyResult<bool> {
    crate::hash_object::lookup_key(block.env, hash, item, remove)
}

fn excluded_by_operands(staged: &Gc<ArrayObject>, block: &Block, item: Value) -> RubyResult<bool> {
    let mut index = 0;
    while let Some(operand) = staged.get(index) {
        let found = if let Some(array) = Gc::<ArrayObject>::from_value(operand) {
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
    receiver: &Gc<ArrayObject>,
    other: Option<&Gc<ArrayObject>>,
    staged: Option<&Gc<ArrayObject>>,
    args: crate::rust_method::MethodArgs,
    count: usize,
    block: &Block,
) -> RubyResult<Value> {
    let (result, owner) = Gc::<ArrayObject>::create(10)?;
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
                if let Some(array) = staged.get(index).and_then(Gc::<ArrayObject>::from_value) {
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
            let item = if other_hash.is_some() { receiver.get(index).unwrap_or(Value::NIL) } else { item };
            result.store(block, result.len(), item)?;
        }
        index = index.wrapping_add(1);
    }
    Ok(owner)
}

fn intersection_pair(left: &Gc<ArrayObject>, right: &Gc<ArrayObject>, block: &Block) -> RubyResult<(Gc<ArrayObject>, Value)> {
    let (result, owner) = Gc::<ArrayObject>::create(10)?;
    if left.len() == 0 || right.len() == 0 {
        return Ok((result, owner));
    }

    let hash = if left.len() > SMALL_ARRAY_LEN || right.len() > SMALL_ARRAY_LEN { Some(build_set(right, block)?) } else { None };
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
    receiver: &Gc<ArrayObject>,
    other: Option<&Gc<ArrayObject>>,
    args: crate::rust_method::MethodArgs,
    count: usize,
    block: &Block,
) -> RubyResult<Value> {
    if let Some(other) = other {
        return intersection_pair(receiver, other, block).map(|(_, owner)| owner);
    }

    let mut left = receiver;
    let mut intermediate;
    let mut owner = Value::NIL;
    let mut index = 0;
    while index < count {
        let operand = args.get(index);
        let right = array_of(block.env, crate::value::coerce_value(block.env, operand, crate::value::ValueConversion::Array)?)?;
        (intermediate, owner) = intersection_pair(left, &right, block)?;
        left = &intermediate;
        index = index.wrapping_add(1);
    }
    Ok(owner)
}

fn intersects(left: &Gc<ArrayObject>, right: &Gc<ArrayObject>, block: &Block) -> RubyResult<bool> {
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
        let found = if let Some(hash) = hash { lookup_set(hash, block, item, false)? } else { contains_eql(right, block, item)? };
        if found {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

fn collect_unique(array: &Gc<ArrayObject>, block: &Block, hash: *mut c_void) -> RubyResult<usize> {
    let has_block = !block.block.is_none();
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

fn initialize(array: &Gc<ArrayObject>, block: &Block, size: Option<Value>, default: Option<Value>) -> RubyResult<u64> {
    let mut length = 0;
    if let Some(size) = size {
        length = if let Some(integer) = size.as_fixnum() {
            integer
        } else {
            if default.is_none() {
                let source = try_convert_array(block.env, size)?;
                if let Some(source) = Gc::<ArrayObject>::from_value(source) {
                    array.assert_mutable(block.env)?;
                    array.replace_with(source);
                    return Ok(0);
                }
            }
            crate::integer_methods::integer_to_i64(block.env, size)?
        };
        if length < 0 || length as usize > MAX_CAPACITY {
            return array_initialize_size_error(block.env, length < 0);
        }
    }

    let has_block = !block.block.is_none();
    array.assert_mutable(block.env)?;
    array.initialize_storage(length as usize, default.unwrap_or(Value::NIL), has_block && size.is_some());
    if !has_block {
        return Ok(0);
    }
    if size.is_none() {
        return array_warn_unused_initialize_block(block.env);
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
fn array_operand(env: crate::env::EnvRef, operand: Value, allow_range: bool) -> RubyResult<ArrayOperand> {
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

fn range_components(env: crate::env::EnvRef, operand: Value) -> RubyResult<Option<(Value, Value, bool)>> {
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
    env: crate::env::EnvRef,
    source: &Gc<ArrayObject>,
    destination: &Gc<ArrayObject>,
    start: usize,
    count: usize,
) -> RubyResult<()> {
    let appended = destination.append_padded_from(*source, start, count);
    if !appended {
        let index = destination.len().wrapping_add(count).wrapping_sub(1);
        use crate::errors::{raise, Part};
        return raise(env, c"IndexError", &[Part::Text(b"index "), Part::Unsigned(index as u64), Part::Text(b" too big")]);
    }
    Ok(())
}

fn array_values_at(
    env: crate::env::EnvRef,
    source: &Gc<ArrayObject>,
    destination: &Gc<ArrayObject>,
    args: crate::rust_method::MethodArgs,
    count: usize,
) -> RubyResult<u64> {
    let original_len = source.len();
    let result = (|| {
        let mut index = 0;
        while index < count {
            let operand = array_operand(env, args.get(index), true)?;
            let (start, width) = if operand.is_range {
                let mut start = operand.start;
                if start < 0 {
                    start = start.wrapping_add(original_len as i64);
                }
                if start < 0 {
                    return array_values_range_error(env, args, index);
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

fn fill(array: &Gc<ArrayObject>, block: &Block, value: Value, start_arg: Value, length_arg: Value, allow_range: bool) -> RubyResult<u64> {
    let original_len = array.len();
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
            return array_fill_range_error(block.env, start_arg);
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

    let by_block = !block.block.is_none();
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
    env: crate::env::EnvRef,
    receiver: *mut c_void,
    destination: *mut c_void,
    args: crate::rust_method::MethodArgs,
    count: usize,
) -> RubyResult<u64> {
    let mut index = 0;
    while index < count {
        let operand = args.get(index);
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
fn append_array(env: crate::env::EnvRef, target: Value, source: Value) -> RubyResult<()> {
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
    access: crate::gc::StorageLock,
}

unsafe impl crate::object::ObjectType for ArrayObject {
    const TYPE: core::ffi::c_int = crate::object::ARRAY;
}

const _: () = assert!(core::mem::offset_of!(ArrayObject, storage) == 48);
const _: () = assert!(core::mem::size_of::<ArrayObject>() <= 128);

// Standalone storage operations can borrow this array independently.
// An outer GcLock still makes sequences of operations atomic.
impl Gc<ArrayObject> {
    /// An empty Array of class `klass` with room for `capacity` elements.
    pub(crate) fn allocate(klass: Value, capacity: usize) -> RubyResult<Self> {
        Self::allocate_with(klass, capacity, &[])
    }

    fn allocate_with(klass: Value, capacity: usize, values: &[Value]) -> RubyResult<Self> {
        let mut storage = ArrayStorage::empty();
        storage.grow(capacity.max(values.len()));
        Self::allocate_initialized(klass, |array| {
            storage.extend_from_slice(values);
            unsafe {
                array.storage().write(storage);
                core::ptr::addr_of_mut!((*array.as_ptr()).access).write(crate::gc::StorageLock::new());
            }
        })
    }

    pub(crate) fn create(capacity: usize) -> RubyResult<(Self, Value)> {
        let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Array);
        let array = Self::allocate(Value::from_bits(klass as u64), capacity)?;
        Ok((array, array.value()))
    }

    pub(crate) fn from_values(values: &[Value]) -> RubyResult<Value> {
        let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Array);
        Ok(Self::allocate_with(Value::from_bits(klass as u64), 0, values)?.value())
    }

    fn storage(&self) -> *mut ArrayStorage {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).storage) }
    }

    fn access(&self) -> &crate::gc::StorageLock {
        unsafe { &(*self.as_ptr()).access }
    }

    // The operation can only manipulate this storage and native buffers.
    fn with<R>(&self, operation: impl FnOnce(&mut ArrayStorage) -> R) -> R {
        let result = self.access().with(|| operation(unsafe { &mut *self.storage() }));
        core::hint::black_box(self.value());
        result
    }

    fn shared_storage(&self, lock: &crate::gc::GcLock) -> *mut ArrayStorage {
        self.access().share(lock);
        self.storage()
    }

    // Gives `operation` this Array's storage and `source`'s, which is None
    // when `source` is this Array.
    fn with_source<R>(&self, source: Self, operation: impl FnOnce(&mut ArrayStorage, Option<&ArrayStorage>) -> R) -> R {
        let result = self.access().with_pair(source.access(), || {
            let source = if source.as_ptr() == self.as_ptr() { None } else { Some(unsafe { &*source.storage() }) };
            operation(unsafe { &mut *self.storage() }, source)
        });
        core::hint::black_box((self.value(), source.value()));
        result
    }

    // A new Array built from, and possibly taking from, this one's storage.
    fn derive_mut<R>(&self, operation: impl FnOnce(&mut ArrayStorage, &mut ArrayStorage) -> R) -> RubyResult<(Self, R)> {
        let (result, _) = Self::create(0)?;
        let outcome = self.with(|source| operation(source, unsafe { &mut *result.storage() }));
        Ok((result, outcome))
    }

    // A new Array holding this one's elements followed by `other`'s, unless
    // the result would be too large.
    fn concatenated(&self, other: Self) -> RubyResult<(Self, bool)> {
        let (result, _) = Self::create(0)?;
        let copied = self
            .access()
            .with_pair(other.access(), || unsafe { (&mut *result.storage()).concat_from(&*self.storage(), &*other.storage()) });
        core::hint::black_box((self.value(), other.value()));
        Ok((result, copied))
    }

    // A new Array built from this one's storage.
    fn derive<R>(&self, operation: impl FnOnce(&ArrayStorage, &mut ArrayStorage) -> R) -> RubyResult<(Self, R)> {
        let (result, _) = Self::create(0)?;
        let outcome = self.with(|source| operation(source, unsafe { &mut *result.storage() }));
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

    fn assert_mutable(&self, env: crate::env::EnvRef) -> RubyResult<()> {
        crate::assert_not_frozen(env, self.value())
    }

    pub(crate) fn len(&self) -> usize {
        self.with(|storage| storage.len())
    }

    /// The contents remain valid until native code releases the heap lock
    /// or any caller modifies the array.
    pub(crate) fn extension_elements(&self) -> *const Value {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*self.shared_storage(&_lock)).as_slice().as_ptr() }
    }

    // The array borrow also keeps the collector from suspending this
    // thread while the argument stack grows. The source can have shrunk.
    pub(crate) fn push_arguments(&self, count: usize) -> usize {
        self.with(|source| {
            let count = count.min(source.len());
            let stack = unsafe { &mut *crate::args::nat_rust_current_arg_stack() };
            stack.extend_from_slice(&source.as_slice()[..count]);
            count
        })
    }

    /// Read a fixed-size record under one storage borrow.
    pub(crate) fn snapshot<const N: usize>(&self) -> Option<[Value; N]> {
        self.with(|storage| storage.as_slice().try_into().ok())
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
        let _lock = crate::gc::GcLock::new();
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
    fn splice(
        &self,
        start: i64,
        width: i64,
        replacement: Option<Self>,
        value: Value,
        frozen: bool,
    ) -> (crate::array_storage::AssignmentResult, usize) {
        use crate::array_storage::Replacement;
        match replacement {
            None => self.with(|storage| {
                let length = storage.len();
                (storage.splice(start, width, Replacement::Value(value), frozen), length)
            }),
            Some(source) => self.with_source(source, |storage, source| {
                let length = storage.len();
                let replacement = source.map_or(Replacement::Itself, Replacement::Array);
                (storage.splice(start, width, replacement, frozen), length)
            }),
        }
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
        let source = if source.as_ptr() == self.as_ptr() { None } else { Some(unsafe { &mut *source.shared_storage(&_lock) }) };
        unsafe { (*self.shared_storage(&_lock)).take_buffer_from(source) };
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
pub(crate) fn copy_array(_env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let _lock = crate::gc::GcLock::new();
    let Some(original) = Gc::<ArrayObject>::from_value(source) else {
        return Ok(source);
    };
    let klass = Value::from_bits(crate::object::value_class(source) as u64);
    let copy = Gc::<ArrayObject>::allocate(klass, original.len())?;
    crate::object::copy_object_header(copy.value(), source);
    copy.append_from(original, 0, original.len());
    Ok(copy.value())
}

/// # Safety
///
/// The collector has exclusive access to this unreachable Array.
pub(crate) unsafe fn has_inline_storage(object: *const c_void) -> bool {
    unsafe { (*object.cast::<ArrayObject>()).storage.is_inline() }
}

/// # Safety
///
/// `object` is an Array being destroyed by the collector.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    // The slot is being reclaimed. Drop a heap buffer if present, with
    // no need to initialize a replacement for inline storage.
    unsafe { core::ptr::drop_in_place(core::ptr::addr_of_mut!((*object.cast::<ArrayObject>()).storage)) };
}

/// # Safety
///
/// `object` is a live Array. The visitor and outcome slots must be valid.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    unsafe { (*object.cast::<ArrayObject>()).storage.trace(visitor) }
}

fn array_inspect(env: crate::env::EnvRef, array: &Gc<ArrayObject>, slot: crate::RecursionSlot) -> RubyResult<Value> {
    let result = {
        with_inspection(slot, array.as_ptr().cast(), |recursive| {
            let empty = array.len() == 0;
            let prefix = if recursive {
                c"[...]"
            } else if empty {
                c"[]"
            } else {
                c"["
            };
            let output = crate::string_from_cstr(prefix, empty && !recursive)?;
            if recursive || empty {
                return Ok(output);
            }

            let mut index = 0;
            while let Some(item) = array.get(index) {
                let rendered = array_inspect_item(env, item)?;
                let comma: &[u8] = if index == 0 { b"" } else { b", " };
                crate::append_parts(output, comma, rendered, b"")?;
                index = index.wrapping_add(1);
            }
            crate::append_parts(output, b"]", Value::NIL, b"")?;
            Ok(output)
        })
    };
    result
}

fn array_hash(env: crate::env::EnvRef, array: &Gc<ArrayObject>, slot: crate::RecursionSlot) -> RubyResult<Value> {
    let result = {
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
fn redundant_hash_item(env: crate::env::EnvRef, array: &Gc<ArrayObject>, item: Value) -> RubyResult<bool> {
    let Some(other) = Gc::<ArrayObject>::from_value(item) else {
        return Ok(false);
    };
    if other.len() != array.len() {
        return Ok(false);
    }
    if other.as_ptr() == array.as_ptr() {
        return Ok(true);
    }
    let slot: crate::RecursionSlot = crate::RecursionSlot::current();
    array_compare_equal(env, array, &other, slot, true)
}

fn join_separator(env: crate::env::EnvRef, separator: Value) -> RubyResult<Value> {
    if separator.is_nil() {
        const US_ASCII: usize = 2;
        return crate::string_object::string_from_slice(b"", crate::encoding::nat_rust_encoding_object(US_ASCII));
    }
    crate::value::coerce_value(env, separator, crate::value::ValueConversion::String)
}

pub(crate) fn join_values(env: crate::env::EnvRef, array: Value, separator: Value) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    join(env, &handle, separator, recursion_slot())
}

// An element of Array#join as a String, or an Array to join recursively
// (the second field).
fn join_item(env: crate::env::EnvRef, item: Value) -> RubyResult<(Value, bool)> {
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

// An all-String join needs no element coercions, so the GC lock keeps the
// inputs stable from the sizing pass through the final copy.
fn join_strings(env: crate::env::EnvRef, array: &Gc<ArrayObject>, separator: Value) -> RubyResult<Option<Value>> {
    use crate::string_object::{append_distinct_string, string_length_at};
    let _lock = crate::gc::GcLock::new();
    let separator = separator.to_bits() as *mut c_void;
    let separator_len = string_length_at(separator);
    let capacity = array.with(|storage| {
        let separators = storage.len().saturating_sub(1).checked_mul(separator_len)?;
        storage.as_slice().iter().try_fold(separators, |total, &item| {
            crate::object::is_string(item).then(|| total.checked_add(string_length_at(item.to_bits() as *mut c_void))).flatten()
        })
    });
    let Some(capacity) = capacity else { return Ok(None) };
    let output = crate::string_from_cstr(c"", false)?;
    crate::string_object::reserve_string(output, capacity)?;
    let target = output.to_bits() as *mut c_void;
    let mut index = 0usize;
    while let Some(item) = array.get(index) {
        if index != 0 {
            append_distinct_string(target, separator)?;
        }
        array_join_append(env, output, item, index == 0)?;
        index = index.wrapping_add(1);
    }
    Ok(Some(output))
}

// The Array owner and recursion slot must stay live across Ruby callbacks.
fn join(env: crate::env::EnvRef, array: &Gc<ArrayObject>, separator: Value, slot: crate::RecursionSlot) -> RubyResult<Value> {
    {
        with_joining(slot, array.as_ptr().cast(), |recursive| {
            if recursive {
                return array_join_recursive(env);
            }
            if array.len() == 0 {
                return crate::string_from_cstr(c"", true);
            }
            let separator = join_separator(env, separator)?;
            if let Some(output) = join_strings(env, array, separator)? {
                return Ok(output);
            }
            let output = crate::string_from_cstr(c"", false)?;
            let mut index = 0;
            while let Some(item) = array.get(index) {
                if index != 0 {
                    crate::append_parts(output, b"", separator, b"")?;
                }
                let (mut item, nested) = join_item(env, item)?;
                if nested {
                    if let Some(child) = Gc::<ArrayObject>::from_value(item) {
                        item = join(env, &child, separator, slot)?;
                    }
                }
                array_join_append(env, output, item, index == 0)?;
                index = index.wrapping_add(1);
            }
            Ok(output)
        })
    }
}

fn fetch(array: &Gc<ArrayObject>, block: &Block, original_index: Value, default_value: Option<Value>) -> RubyResult<Value> {
    let has_block = !block.block.is_none();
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
    array_fetch_error(block.env, index, size)
}

fn find_association(env: crate::env::EnvRef, array: &Gc<ArrayObject>, needle: Value, column: usize) -> RubyResult<Value> {
    let mut index = 0;
    while let Some(item) = array.get(index) {
        let row = try_convert_array(env, item)?;
        if let Some(key) = Gc::<ArrayObject>::from_value(row).and_then(|row| row.get(column)) {
            if elements_equal(env, key, needle, Comparison::Equal)? {
                return Ok(row);
            }
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::NIL)
}

fn equal(env: crate::env::EnvRef, left: &Gc<ArrayObject>, right: &Gc<ArrayObject>, comparison: Comparison) -> RubyResult<bool> {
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

fn array_compare_equal(
    env: crate::env::EnvRef,
    left: &Gc<ArrayObject>,
    right: &Gc<ArrayObject>,
    slot: crate::RecursionSlot,
    strict: bool,
) -> RubyResult<bool> {
    let comparison = if strict { Comparison::Eql } else { Comparison::Equal };
    let result = if left.len() != right.len() {
        Ok(false)
    } else {
        {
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

fn order(env: crate::env::EnvRef, left: &Gc<ArrayObject>, right: &Gc<ArrayObject>, recursive: bool) -> RubyResult<Value> {
    let zero = Value::from_nonnegative_fixnum(0);
    let count = if recursive { 0 } else { left.len().min(right.len()) };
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

fn array_compare_order(
    env: crate::env::EnvRef,
    left: &Gc<ArrayObject>,
    right: &Gc<ArrayObject>,
    slot: crate::RecursionSlot,
) -> RubyResult<Value> {
    let result = {
        with_comparison(slot, left.as_ptr().cast(), right.as_ptr().cast(), Comparison::Order, |recursive| {
            order(env, left, right, recursive)
        })
    };
    result
}

fn search_matches(block: &Block, element: Value, needle: Option<Value>) -> RubyResult<bool> {
    match needle {
        Some(needle) => elements_equal(block.env, element, needle, Comparison::Equal),
        None => Ok(block.run(&[element])?.is_truthy()),
    }
}

fn find_index(array: &Gc<ArrayObject>, block: &Block, needle: Option<Value>, reverse: bool, mut cursor: usize) -> RubyResult<Value> {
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

fn delete(array: &Gc<ArrayObject>, block: &Block, target: Value) -> RubyResult<Value> {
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
        return if block.block.is_none() { Ok(Value::NIL) } else { block.run(&[target]) };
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
    Gc::<ArrayObject>::from_values(&[first, second])
}

fn array_conversion(env: crate::env::EnvRef, input: Value, method: &CStr) -> RubyResult<Option<Value>> {
    if Gc::<ArrayObject>::from_value(input).is_some() {
        return Ok(Some(input));
    }
    let Some(array) = call_optional_conversion(env, input, method)? else {
        return Ok(None);
    };
    if array.is_nil() {
        return Ok(None);
    }
    if Gc::<ArrayObject>::from_value(array).is_some() {
        return Ok(Some(array));
    }
    conversion_error(env, input, c"Array", ConversionError::BadResult(method, array)).map(Some)
}

pub(crate) fn singleton_array(env: crate::env::EnvRef, input: Value) -> RubyResult<(Gc<ArrayObject>, Value)> {
    let (array, value) = Gc::<ArrayObject>::create(1)?;
    let no_block = Block::empty(env);
    array.store(&no_block, 0, input)?;
    Ok((array, value))
}

pub(crate) fn destructure_array(env: crate::env::EnvRef, input: Value) -> RubyResult<(Gc<ArrayObject>, Value)> {
    match array_conversion(env, input, c"to_ary")? {
        Some(source) => array_snapshot(env, source),
        None => singleton_array(env, input),
    }
}

fn array_snapshot(env: crate::env::EnvRef, source: Value) -> RubyResult<(Gc<ArrayObject>, Value)> {
    let (array, copy) = Gc::<ArrayObject>::create(0)?;
    append_array(env, copy, source)?;
    Ok((array, copy))
}

pub(crate) fn append_splat(env: crate::env::EnvRef, destination: Value, input: Value) -> RubyResult<()> {
    if input.is_nil() {
        return Ok(());
    }
    if let Some(source) = array_conversion(env, input, c"to_a")? {
        return append_array(env, destination, source);
    }
    let Some(array) = Gc::<ArrayObject>::from_value(destination) else {
        // The compiler always supplies an Array destination.
        return conversion_error(env, destination, c"Array", ConversionError::Implicit).map(|_| ());
    };
    let no_block = Block::empty(env);
    array.store(&no_block, array.len(), input)
}

pub(crate) fn case_equal(env: crate::env::EnvRef, input: Value, pattern: Value, splat: bool) -> RubyResult<Value> {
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
pub(crate) fn store_value(array: *mut c_void, block: &Block, index: usize, value: Value) -> RubyResult<()> {
    let array = array_of(block.env, Value::from_bits(array as u64))?;
    array.assert_mutable(block.env)?;
    array.set(index, value);
    Ok(())
}

pub(crate) fn fetch_values(
    args: crate::rust_method::MethodArgs,
    count: usize,
    block: &Block,
    mut fetch: impl FnMut(&Block, Value) -> RubyResult<Value>,
) -> RubyResult<Value> {
    let (destination, result) = Gc::<ArrayObject>::create(count)?;
    let mut index = 0;
    while index < count {
        let key = args.get(index);
        let value = fetch(block, key)?;
        destination.store(block, index, value)?;
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn each(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        block.run(&[element])?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn each_index(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<()> {
    let mut index = 0;
    while index < array.len() {
        // The backing buffer stores at least one machine word per index,
        // so a valid index fits in a fixnum.
        block.run(&[Value::from_nonnegative_fixnum(index)])?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn reverse_each(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<()> {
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

fn drop_while(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<u64> {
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

fn traverse_array(
    env: crate::env::EnvRef,
    block: crate::Block<'_>,
    array: &Gc<ArrayObject>,
    traversal: ArrayTraversal,
) -> RubyResult<Value> {
    if block.is_null() {
        let (name, sized) = match traversal {
            ArrayTraversal::Each => (c"each", true),
            ArrayTraversal::EachIndex => (c"each_index", true),
            ArrayTraversal::ReverseEach => (c"reverse_each", true),
            ArrayTraversal::DropWhile => (c"drop_while", false),
        };
        return array_enumerator(env, array.as_ptr().cast(), name, sized);
    }

    let result = (|| {
        match traversal {
            ArrayTraversal::Each => each(array, &block)?,
            ArrayTraversal::EachIndex => each_index(array, &block)?,
            ArrayTraversal::ReverseEach => reverse_each(array, &block)?,
            ArrayTraversal::DropWhile => {
                let offset = drop_while(array, &block)?;
                return array.copy_tail(offset);
            }
        }
        Ok(array.value())
    })();
    result
}

fn map(copy: &Gc<ArrayObject>, block: &Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = copy.get(index) {
        let mapped = block.run(&[element])?;
        // The copy is private to map, so the block cannot change its length.
        copy.replace_existing(index, mapped);
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn map_in_place(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        let mapped = block.run(&[element])?;
        // The block can shrink or freeze the receiver before this store.
        array.store(block, index, mapped)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn map_array(env: crate::env::EnvRef, block: crate::Block<'_>, array: &Gc<ArrayObject>, in_place: bool) -> RubyResult<Value> {
    if block.is_null() {
        let name = if in_place { c"map!" } else { c"map" };
        return array_enumerator(env, array.as_ptr().cast(), name, true);
    }

    let result = (|| {
        if in_place {
            array.assert_mutable(env)?;
            map_in_place(array, &block)?;
            Ok(array.value())
        } else {
            let copy = array.copy()?;
            map(&copy, &block)?;
            Ok(copy.value())
        }
    })();
    result
}

fn filter(copy: &Gc<ArrayObject>, block: &Block, keep_truthy: bool) -> RubyResult<usize> {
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

fn filter_in_place(array: &Gc<ArrayObject>, block: &Block, keep_truthy: bool) -> RubyResult<bool> {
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
            Err(RubyExit::Exception(exception)) => Some(unsafe { ExceptionScope::enter(block.env, exception) }),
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

fn filter_array(env: crate::env::EnvRef, block: crate::Block<'_>, array: &Gc<ArrayObject>, operation: ArrayFilter) -> RubyResult<Value> {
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

    let outcome = (|| {
        if matches!(result, FilterReturn::Copy) {
            let copy = array.copy()?;
            let size = filter(&copy, &block, keep_truthy)?;
            if size < copy.len() {
                copy.resize(size, Value::NIL);
            }
            return Ok(copy.value());
        }

        array.assert_mutable(env)?;
        let changed = filter_in_place(array, &block, keep_truthy)?;
        if changed || matches!(result, FilterReturn::AlwaysSelf) {
            Ok(array.value())
        } else {
            Ok(Value::NIL)
        }
    })();
    outcome
}

fn compare(block: &Block, left: Value, right: Value) -> RubyResult<i64> {
    let block_result = if block.block.is_none() { None } else { Some(block.run(&[left, right])?) };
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
        block.env,
        c"ArgumentError",
        &[
            Part::Text(b"comparison of "),
            Part::Display(left_class),
            Part::Text(b" with "),
            Part::Display(right_class),
            Part::Text(b" failed"),
        ],
    )
}

fn extreme(array: &Gc<ArrayObject>, count: Value, preferred: core::cmp::Ordering, block: &Block) -> RubyResult<Value> {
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

fn ranked_extremes(array: &Gc<ArrayObject>, count: Value, preferred: core::cmp::Ordering, block: &Block) -> RubyResult<Value> {
    let count = crate::integer_methods::integer_to_i64(block.env, count)?;
    if count < 0 {
        return array_extreme_count_error(block.env, count);
    }
    let limit = count as usize;
    let (ranked, result) = Gc::<ArrayObject>::create(limit.min(array.len()))?;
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

fn minmax(array: &Gc<ArrayObject>, block: &Block) -> RubyResult<Value> {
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

fn sort_less(block: &Block, left: Value, right: Value) -> RubyResult<bool> {
    let block_result = if block.block.is_none() { None } else { Some(block.run(&[left, right])?) };
    if let Some(result) = block_result {
        if crate::responds_to(block.env, result, c"<")? {
            return Ok(crate::send_with_arguments(block.env, result, c"<", &[Value::from_fixnum(0)])?.is_truthy());
        }
        use crate::errors::{raise, Part};
        let class = crate::object::real_class(result);
        return raise(block.env, c"ArgumentError", &[Part::Text(b"comparison of "), Part::Display(class), Part::Text(b" with 0 failed")]);
    }
    let result = crate::send_with_arguments(block.env, left, c"<=>", &[right])?;
    if !crate::object::is_integer(result) {
        return comparison_failed(block, left, right);
    }
    Ok(crate::integer_methods::compare_integers(result, Value::from_fixnum(0)) == core::cmp::Ordering::Less)
}

// Both arrays, if present, have the same initialized range and are private to
// the sort. Ruby callbacks cannot mutate either backing buffer.
fn sort_range(copy: &Gc<ArrayObject>, keys: Option<&Gc<ArrayObject>>, block: &Block, start: usize, end: usize) -> RubyResult<()> {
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

fn sort_by(array: &Gc<ArrayObject>, values: &Gc<ArrayObject>, keys: &Gc<ArrayObject>, block: &Block) -> RubyResult<u64> {
    let mut index = 0;
    // Read the live receiver after each callback. Keep completed entries in
    // two private Ruby arrays so the collector traces both values and keys.
    while let Some(value) = array.get(index) {
        let key = block.run(&[value])?;
        values.store(block, index, value)?;
        keys.store(block, index, key)?;
        index = index.wrapping_add(1);
    }

    let mut comparison = Block::empty(block.env);
    sort_range(values, Some(keys), &mut comparison, 0, index)?;
    Ok(0)
}

fn array_of(env: crate::env::EnvRef, array: Value) -> RubyResult<Gc<ArrayObject>> {
    match Gc::<ArrayObject>::from_value(array) {
        Some(array) => Ok(array),
        None => {
            use crate::errors::{raise, Part};
            raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(array), Part::Text(b" (expected Array)")])
        }
    }
}

fn array_outcome(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn traverse_method(env: crate::env::EnvRef, array: Value, block: crate::Block<'_>, traversal: ArrayTraversal) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    traverse_array(env, block, &handle, traversal)
}

fn filter_method(env: crate::env::EnvRef, array: Value, block: crate::Block<'_>, operation: ArrayFilter) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    filter_array(env, block, &handle, operation)
}

fn map_method(env: crate::env::EnvRef, array: Value, block: crate::Block<'_>, in_place: bool) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    map_array(env, block, &handle, in_place)
}

crate::rust_method::rust_method!(nat_rust_array_each, |env, array, _, _, block| traverse_method(env, array, block, ArrayTraversal::Each));
crate::rust_method::rust_method!(nat_rust_array_each_index, |env, array, _, _, block| traverse_method(
    env,
    array,
    block,
    ArrayTraversal::EachIndex
));
crate::rust_method::rust_method!(nat_rust_array_reverse_each, |env, array, _, _, block| traverse_method(
    env,
    array,
    block,
    ArrayTraversal::ReverseEach
));
crate::rust_method::rust_method!(nat_rust_array_drop_while, |env, array, _, _, block| traverse_method(
    env,
    array,
    block,
    ArrayTraversal::DropWhile
));
crate::rust_method::rust_method!(nat_rust_array_map_method, |env, array, _, _, block| map_method(env, array, block, false));
crate::rust_method::rust_method!(nat_rust_array_map_bang, |env, array, _, _, block| map_method(env, array, block, true));
crate::rust_method::rust_method!(nat_rust_array_select, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::Select));
crate::rust_method::rust_method!(nat_rust_array_reject, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::Reject));
crate::rust_method::rust_method!(nat_rust_array_select_bang, |env, array, _, _, block| filter_method(
    env,
    array,
    block,
    ArrayFilter::SelectInPlace
));
crate::rust_method::rust_method!(nat_rust_array_reject_bang, |env, array, _, _, block| filter_method(
    env,
    array,
    block,
    ArrayFilter::RejectInPlace
));
crate::rust_method::rust_method!(nat_rust_array_keep_if, |env, array, _, _, block| filter_method(env, array, block, ArrayFilter::KeepIf));
crate::rust_method::rust_method!(nat_rust_array_delete_if, |env, array, _, _, block| filter_method(
    env,
    array,
    block,
    ArrayFilter::DeleteIf
));
crate::rust_method::rust_method!(nat_rust_array_fetch_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    let fallback = if args.len() > 1 { Some(args.get(1)) } else { None };
    fetch(&handle, &block, args.get(0), fallback)
});
crate::rust_method::rust_method!(nat_rust_array_fetch_values_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    fetch_values(args, args.len(), &block, |block, index| fetch(&handle, block, index, None))
});

fn recursion_slot() -> crate::RecursionSlot {
    crate::RecursionSlot::current()
}

fn optional_argument(args: &crate::rust_method::MethodArgs) -> Value {
    if args.len() > 0 {
        args.get(0)
    } else {
        Value::NIL
    }
}

crate::rust_method::rust_method!(nat_rust_array_max, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    extreme(&handle, optional_argument(&args), core::cmp::Ordering::Greater, &block)
});
crate::rust_method::rust_method!(nat_rust_array_min, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    extreme(&handle, optional_argument(&args), core::cmp::Ordering::Less, &block)
});
crate::rust_method::rust_method!(nat_rust_array_minmax_method, |env, array, _, _, block| {
    let handle = array_of(env, array)?;
    minmax(&handle, &block)
});
crate::rust_method::rust_method!(nat_rust_array_inspect_method, |env, array, _, _, _| {
    let handle = array_of(env, array)?;
    array_inspect(env, &handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_array_join_method, |env, array, args, _, _| {
    let separator = optional_argument(&args);
    let separator = if separator.is_nil() { crate::read_global(env, c"$,")? } else { separator };
    join_values(env, array, separator)
});
crate::rust_method::rust_method!(nat_rust_array_hash_method, |env, array, _, _, _| {
    let handle = array_of(env, array)?;
    array_hash(env, &handle, recursion_slot())
});
crate::rust_method::rust_method!(nat_rust_array_product_method, |_, array, args, _, block| { product(array, args, args.len(), &block) });
crate::rust_method::rust_method!(nat_rust_array_values_at_method, |env, array, args, _, _| {
    let source = array_of(env, array)?;
    let (destination, result) = Gc::<ArrayObject>::create(args.len())?;
    array_values_at(env, &source, &destination, args, args.len())?;
    Ok(result)
});

fn bsearch_method(env: crate::env::EnvRef, array: Value, block: crate::Block<'_>, return_index: bool) -> RubyResult<Value> {
    if block.is_null() {
        let name = if return_index { c"bsearch_index" } else { c"bsearch" };
        let method = crate::value::intern_method_name(name)?;
        return crate::send_with_arguments(env, array, c"enum_for", &[method]);
    }
    let handle = array_of(env, array)?;
    bsearch::array_index(handle.len(), &block, |index| handle.get(index).unwrap_or(Value::NIL)).map(|index| match index {
        Some(index) if return_index => Value::from_nonnegative_fixnum(index),
        Some(index) => handle.get(index).unwrap_or(Value::NIL),
        None => Value::NIL,
    })
}

fn association_method(env: crate::env::EnvRef, array: Value, needle: Value, column: usize) -> RubyResult<Value> {
    let handle = array_of(env, array)?;
    find_association(env, &handle, needle, column)
}

crate::rust_method::rust_method!(nat_rust_array_bsearch_method, |env, array, _, _, block| bsearch_method(env, array, block, false));
crate::rust_method::rust_method!(nat_rust_array_bsearch_index, |env, array, _, _, block| bsearch_method(env, array, block, true));
crate::rust_method::rust_method!(nat_rust_array_assoc, |env, array, args, _, _| association_method(env, array, args.get(0), 0));
crate::rust_method::rust_method!(nat_rust_array_rassoc, |env, array, args, _, _| association_method(env, array, args.get(0), 1));
crate::rust_method::rust_method!(nat_rust_array_delete_method, |env, array, args, _, block| {
    let handle = array_of(env, array)?;
    delete(&handle, &block, args.get(0))
});
crate::rust_method::rust_method!(nat_rust_array_intersect_p, |env, array, args, _, _| {
    let other = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::Array)?;
    let (left, right) = (array_of(env, array)?, array_of(env, other)?);
    let block = Block::empty(env);
    Ok(Value::from_bool(intersects(&left, &right, &block)?))
});

// Array methods that work on the storage directly, under the collector lock.

const PORTION_FIRST: u8 = 0;
const PORTION_LAST: u8 = 1;
const PORTION_DROP: u8 = 2;

fn native_index(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    crate::integer_methods::integer_to_i64(env, value)
}

fn array_count(env: crate::env::EnvRef, value: Value, negative: &core::ffi::CStr) -> RubyResult<u64> {
    let count = native_index(env, value)?;
    if count < 0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", negative);
    }
    Ok(count as u64)
}

fn new_array() -> RubyResult<(Gc<ArrayObject>, Value)> {
    Gc::<ArrayObject>::create(0)
}

fn copy_portion(env: crate::env::EnvRef, array: Value, count: u64, portion: u8) -> RubyResult<Value> {
    let (result, ()) = array_of(env, array)?.derive(|source, result| source.copy_portion_to(result, count, portion))?;
    Ok(result.value())
}

pub(crate) fn take_at(env: crate::env::EnvRef, array: Value, index: i64) -> RubyResult<Value> {
    let frozen = crate::object::value_is_frozen(array);
    match array_of(env, array)?.take_at(index, frozen) {
        Ok(value) => Ok(value),
        Err(crate::array_storage::Frozen) => crate::assert_not_frozen(env, array).map(|()| Value::NIL),
    }
}

fn take_end(env: crate::env::EnvRef, array: Value, args: &crate::rust_method::MethodArgs, front: bool) -> RubyResult<Value> {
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
        text.push(b'-')?;
    }
    while count > 0 {
        count = count.wrapping_sub(1);
        text.push(digits.get(count).copied().unwrap_or(b'0'))?;
    }
    crate::string_object::string_from_slice(&text[..], crate::encoding::nat_rust_ascii_encoding())
}

fn index_error(env: crate::env::EnvRef, parts: &[Value]) -> RubyResult<Value> {
    let message = crate::format_start(c"")?;
    let mut index = 0;
    while let Some(&part) = parts.get(index) {
        let text = crate::send_with_arguments(env, part, c"to_s", &[])?;
        crate::send_with_arguments(env, message, c"<<", &[text])?;
        index = index.wrapping_add(1);
    }
    let class = crate::top_level_constant(env, c"IndexError")?;
    let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

fn insert_values(
    env: crate::env::EnvRef,
    array: Value,
    index: i64,
    args: &crate::rust_method::MethodArgs,
    skip: usize,
) -> RubyResult<Value> {
    use crate::array_storage::AssignmentResult;
    let count = args.len().saturating_sub(skip);
    if count == 0 {
        return Ok(array);
    }
    // The values stay live in the argument frame while this copy is in use.
    let values: alloc::vec::Vec<_> = (skip..args.len()).map(|index| args.get(index)).collect();
    let frozen = crate::object::value_is_frozen(array);
    let (status, length) = array_of(env, array)?.with(|storage| {
        let length = storage.len();
        (storage.insert_slice(index, &values, frozen), length)
    });
    match status {
        AssignmentResult::Ok => Ok(array),
        AssignmentResult::StartOutOfRange => {
            let minimum = Value::from_fixnum((length as i64).wrapping_add(1));
            let parts =
                [crate::format_start(c"index ")?, integer_text(index)?, crate::format_start(c" too small for array; minimum: -")?, minimum];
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
        return Ok(array_of(env, array)?.at(0));
    }
    let count = array_count(env, args.get(0), c"negative array size")?;
    copy_portion(env, array, count, PORTION_FIRST)
});
crate::rust_method::rust_method!(nat_rust_array_last, |env, array, args, _, _| {
    if args.len() == 0 {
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

fn find_index_method(
    env: crate::env::EnvRef,
    array: Value,
    args: &crate::rust_method::MethodArgs,
    block: crate::Block<'_>,
    reverse: bool,
    offset: Option<Value>,
) -> RubyResult<Value> {
    if args.len() == 0 && block.is_null() {
        let name = if reverse { c"rindex" } else { c"index" };
        let method = crate::value::intern_method_name(name)?;
        if let Some(offset) = offset {
            // Delay offset coercion until the enumerator is consumed.
            let keywords = crate::hash_object::new_hash()?;
            crate::hash_object::put_if_absent(env, keywords, crate::value::intern_method_name(c"offset")?, offset)?;
            let frame = crate::args::Args::push_values(&[method, keywords], true)?;
            let enum_for = crate::value::intern_method_name(c"enum_for")?;
            return crate::value::forward_send(env, array, crate::symbol_object::SymbolRef::expect(enum_for), &frame, None, false);
        }
        return crate::send_with_arguments(env, array, c"enum_for", &[method]);
    }
    if args.len() > 0 && !block.is_null() {
        let message = crate::format_start(c"given block not used")?;
        crate::errors::nat_rust_env_warn_message(env, message)?;
    }
    let handle = array_of(env, array)?;
    let needle = if args.len() > 0 { Some(args.get(0)) } else { None };
    let cursor = if let Some(offset) = offset {
        let position = native_index(env, offset)?;
        // Coercion may resize the receiver. Reverse searches use an exclusive cursor.
        let len = handle.len();
        let position = if position < 0 {
            let Some(index) = len.checked_add_signed(position as isize) else { return Ok(Value::NIL) };
            index
        } else {
            position as usize
        };
        if reverse {
            position.saturating_add(1).min(len)
        } else {
            position
        }
    } else if reverse {
        handle.len()
    } else {
        0
    };
    find_index(&handle, &block, needle, reverse, cursor)
}

fn equal_arrays(env: crate::env::EnvRef, left: Value, right: Value, strict: bool) -> RubyResult<bool> {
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
    array_of(env, array)?.resize(0, Value::NIL);
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_index, |env, array, args, kw, block| find_index_method(
    env,
    array,
    &args,
    block,
    false,
    kw.get(0)
));
crate::rust_method::rust_method!(nat_rust_array_rindex, |env, array, args, kw, block| find_index_method(
    env,
    array,
    &args,
    block,
    true,
    kw.get(0)
));
crate::rust_method::rust_method!(nat_rust_array_include_p, |env, array, args, _, _| {
    let handle = array_of(env, array)?;
    let needle = args.get(0);
    let block = Block::empty(env);
    let found = find_index(&handle, &block, Some(needle), false, 0)?;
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

fn to_ary(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    crate::value::coerce_value(env, value, crate::value::ValueConversion::Array)
}

fn duplicate(env: crate::env::EnvRef, array: Value) -> RubyResult<Value> {
    Ok(array_of(env, array)?.copy()?.value())
}

fn staged_array(count: usize) -> RubyResult<Gc<ArrayObject>> {
    Ok(Gc::<ArrayObject>::create(count)?.0)
}

crate::rust_method::rust_method!(nat_rust_array_ltlt, |env, array, args, _, _| {
    crate::assert_not_frozen(env, array)?;
    array_of(env, array)?.push(args.get(0));
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_sub, |env, array, args, _, _| {
    let other = to_ary(env, args.get(0))?;
    let right = array_of(env, other)?;
    if right.len() == 0 {
        return duplicate(env, array);
    }
    let receiver = array_of(env, array)?;
    let mut call_block = Block::empty(env);
    difference(&receiver, Some(&right), None, crate::rust_method::MethodArgs::empty(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_difference_method, |env, array, args, _, _| {
    if args.len() == 0 {
        return duplicate(env, array);
    }
    let staged = staged_array(args.len())?;
    let receiver = array_of(env, array)?;
    let mut call_block = Block::empty(env);
    difference(&receiver, None, Some(&staged), args, args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_and, |env, array, args, _, _| {
    let right = array_of(env, to_ary(env, args.get(0))?)?;
    let receiver = array_of(env, array)?;
    let mut call_block = Block::empty(env);
    intersection(&receiver, Some(&right), crate::rust_method::MethodArgs::empty(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_intersection_method, |env, array, args, _, _| {
    let copy = duplicate(env, array)?;
    if args.len() == 0 {
        return Ok(copy);
    }
    let receiver = array_of(env, copy)?;
    let mut call_block = Block::empty(env);
    intersection(&receiver, None, args, args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_or, |env, array, args, _, _| {
    let right = array_of(env, to_ary(env, args.get(0))?)?;
    let receiver = array_of(env, array)?;
    let mut call_block = Block::empty(env);
    union(&receiver, Some(&right), None, crate::rust_method::MethodArgs::empty(), 0, &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_union_method, |env, array, args, _, _| {
    let receiver = array_of(env, array)?;
    let mut call_block = Block::empty(env);
    if args.len() == 0 {
        return union(&receiver, None, None, crate::rust_method::MethodArgs::empty(), 0, &mut call_block);
    }
    let staged = staged_array(args.len())?;
    union(&receiver, None, Some(&staged), args, args.len(), &mut call_block)
});
crate::rust_method::rust_method!(nat_rust_array_sort_method, |env, array, _, _, block| {
    let copy = array_of(env, array)?.copy()?;
    {
        sort_range(&copy, None, &block, 0, copy.len())?
    };
    Ok(copy.value())
});

fn module_inspect(value: Value) -> RubyResult<Value> {
    crate::module_object::nat_rust_module_inspect_string(crate::object::real_class(value))
}

pub(crate) fn try_convert_array(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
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
    crate::env::raise_exception(env, exception)
}

fn replace_storage(env: crate::env::EnvRef, array: Value, source: &Gc<ArrayObject>) -> RubyResult<()> {
    crate::assert_not_frozen(env, array)?;
    array_of(env, array)?.move_from(*source);
    Ok(())
}

fn unique_values(env: crate::env::EnvRef, array: Value, block: crate::Block<'_>) -> RubyResult<Option<Value>> {
    let hash = crate::hash_object::new_hash()?;
    let handle = array_of(env, array)?;
    let changed = collect_unique(&handle, &block, hash.to_bits() as *mut c_void)? != handle.len();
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
    concat(env, receiver, target, args, count)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_multiply, |env, array, args, _, _| {
    let factor = args.get(0);
    let separator = crate::string_object::try_convert_string(env, factor)?;
    if !separator.is_nil() {
        let handle = array_of(env, array)?;
        return join(env, &handle, separator, recursion_slot());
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
    array_of(env, array)?.replace_with(array_of(env, source)?);
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_sort_bang, |env, array, _, _, block| {
    crate::assert_not_frozen(env, array)?;
    if array_of(env, array)?.len() < 2 {
        return Ok(array);
    }
    let sorted = array_of(env, array)?.copy()?;
    {
        sort_range(&sorted, None, &block, 0, sorted.len())?
    };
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

fn extract_slice(env: crate::env::EnvRef, array: Value, start: i64, end: i64, end_kind: u8, remove: bool) -> RubyResult<Value> {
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

pub(crate) fn extension_subseq(env: crate::env::EnvRef, array: Value, start: i64, length: i64) -> RubyResult<Value> {
    if start < 0 || length < 0 {
        return Ok(Value::NIL);
    }
    extract_slice(env, array, start, length, 0, false)
}

fn slice_sequence(env: crate::env::EnvRef, array: Value, sequence: Value) -> RubyResult<Value> {
    use crate::array_storage::SequenceSliceResult;
    let fields = crate::arithmetic_sequence_object::fields(sequence);
    let step = native_index(env, fields.step)?;
    let convert = |value: Value| -> RubyResult<i64> {
        if value.is_nil() {
            Ok(0)
        } else {
            native_index(env, value)
        }
    };
    let (begin, end) = if step < 0 {
        let end = convert(fields.end)?;
        (convert(fields.begin)?, end)
    } else {
        let begin = convert(fields.begin)?;
        (begin, convert(fields.end)?)
    };
    let begin = (!fields.begin.is_nil()).then_some(begin);
    let end = (!fields.end.is_nil()).then_some(end);
    let (result, status) =
        array_of(env, array)?.derive(|source, result| source.copy_sequence_to(result, begin, end, step, fields.exclusive))?;
    match status {
        SequenceSliceResult::Valid => Ok(result.value()),
        SequenceSliceResult::Invalid => Ok(Value::NIL),
        SequenceSliceResult::ZeroStep => crate::integer_methods::integer_error(env, c"ArgumentError", c"slice step cannot be zero"),
        SequenceSliceResult::OutOfRange => {
            let inspected = crate::send_with_arguments(env, sequence, c"inspect", &[])?;
            let message = crate::send_with_arguments(env, inspected, c"+", &[crate::format_start(c" out of range")?])?;
            let error = crate::top_level_constant(env, c"RangeError")?;
            let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
            crate::env::raise_exception(env, exception)
        }
    }
}

pub(crate) fn slice_array(env: crate::env::EnvRef, array: Value, index: Value, length: Option<Value>, remove: bool) -> RubyResult<Value> {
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
    fill(&handle, &block, object.unwrap_or(Value::NIL), start.unwrap_or(Value::NIL), length.unwrap_or(Value::NIL), length.is_none())?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_initialize_method, |env, array, args, _, block| {
    crate::assert_not_frozen(env, array)?;
    let handle = array_of(env, array)?;
    let size = if args.len() > 0 { Some(args.get(0)) } else { None };
    let default = if args.len() > 1 { Some(args.get(1)) } else { None };
    initialize(&handle, &block, size, default)?;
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
    let (_, values) = Gc::<ArrayObject>::create(count)?;
    let (_, keys) = Gc::<ArrayObject>::create(count)?;
    let (receiver, sorted, cached) = (array_of(env, array)?, array_of(env, values)?, array_of(env, keys)?);
    sort_by(&receiver, &sorted, &cached, &block)?;
    replace_storage(env, array, &sorted)?;
    Ok(array)
});
crate::rust_method::rust_method!(nat_rust_array_square_new, |_, class, args, _, _| {
    let handle = Gc::<ArrayObject>::allocate(class, 0)?;
    let result = handle.value();
    let mut index = 0;
    while index < args.len() {
        handle.push(args.get(index));
        index = index.wrapping_add(1);
    }
    Ok(result)
});

fn check_assignment(
    env: crate::env::EnvRef,
    array: Value,
    status: crate::array_storage::AssignmentResult,
    index: i64,
    width: i64,
    minimum: usize,
) -> RubyResult<()> {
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
            return crate::env::raise_exception(env, exception);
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

fn flatten_depth(env: crate::env::EnvRef, args: &crate::rust_method::MethodArgs) -> RubyResult<i32> {
    if args.len() == 0 || args.get(0).is_nil() {
        return Ok(-1);
    }
    let depth = native_index(env, args.get(0))?;
    if depth > i32::MAX as i64 || depth < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'int'");
    }
    Ok(depth as i32)
}

fn flatten_into(env: crate::env::EnvRef, depth: i32, source: Value, destination: Value) -> RubyResult<bool> {
    let (_, stack) = Gc::<ArrayObject>::create(0)?;
    let (_, path) = Gc::<ArrayObject>::create(0)?;
    let (source, destination, stack, path) =
        (array_of(env, source)?, array_of(env, destination)?, array_of(env, stack)?, array_of(env, path)?);
    let block = Block::empty(env);
    Ok(flatten(&source, &destination, &stack, &path, depth, &block)? != 0)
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

fn call_enumerable(
    env: crate::env::EnvRef,
    array: Value,
    name: &core::ffi::CStr,
    args: crate::rust_method::MethodArgs,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let enumerable = crate::top_level_constant(env, c"Enumerable")?;
    let symbol = crate::value::intern_method_name(name)?;
    let Some((method, _)) = crate::module_object::nat_rust_module_lookup_method(enumerable, symbol) else { crate::abort() };
    args.with_native(|frame| array_outcome(|p| crate::method::nat_rust_invoke_bound_method(env, array, method, frame, block.cell(), p)))
}

fn call_enumerable_predicate(
    env: crate::env::EnvRef,
    array: Value,
    name: &core::ffi::CStr,
    args: &crate::rust_method::MethodArgs,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let pattern = args.len() > 0 && crate::object::type_of(args.get(0)) == crate::object::REGEXP;
    let result = call_enumerable(env, array, name, *args, block)?;
    if pattern {
        crate::env::nat_rust_env_propagate_last_match(env);
    }
    Ok(result)
}

crate::rust_method::rust_method!(nat_rust_array_any_p, |env, array, args, _, block| call_enumerable_predicate(
    env, array, c"any?", &args, block
));
crate::rust_method::rust_method!(nat_rust_array_none_p, |env, array, args, _, block| call_enumerable_predicate(
    env, array, c"none?", &args, block
));
crate::rust_method::rust_method!(nat_rust_array_one_p, |env, array, args, _, block| call_enumerable_predicate(
    env, array, c"one?", &args, block
));
crate::rust_method::rust_method!(nat_rust_array_cycle, |env, array, args, _, block| call_enumerable(env, array, c"cycle", args, block));
crate::rust_method::rust_method!(nat_rust_array_sum, |env, array, args, _, block| call_enumerable(env, array, c"sum", args, block));
crate::rust_method::rust_method!(nat_rust_array_to_h, |env, array, args, _, block| call_enumerable(env, array, c"to_h", args, block));
crate::rust_method::rust_method!(nat_rust_array_zip, |env, array, args, _, block| call_enumerable(env, array, c"zip", args, block));

fn array_initialize_size_error<T>(env: crate::env::EnvRef, negative: bool) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(if negative { b"negative array size" } else { b"array size too big" })])
}

pub(crate) fn array_values_range_error<T>(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs, index: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"RangeError", &[Part::Inspect(args.get(index)), Part::Text(b" out of range")])
}

fn array_fill_range_error<T>(env: crate::env::EnvRef, range: Value) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"RangeError", &[Part::Inspect(range), Part::Text(b" out of range")])
}

fn array_join_recursive<T>(env: crate::env::EnvRef) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"recursive array join")])
}

fn array_fetch_error<T>(env: crate::env::EnvRef, index: i64, size: usize) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(
        env,
        c"IndexError",
        &[
            Part::Text(b"index "),
            Part::Integer(index),
            Part::Text(b" outside of array bounds: "),
            Part::Integer((size as i64).wrapping_neg()),
            Part::Text(b"..."),
            Part::Integer(size as i64),
        ],
    )
}

fn array_extreme_count_error<T>(env: crate::env::EnvRef, count: i64) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"negative size ("), Part::Integer(count), Part::Text(b")")])
}

fn array_product_size_error<T>(env: crate::env::EnvRef) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"RangeError", &[Part::Text(b"too big to product")])
}

fn array_flatten_recursive_error<T>(env: crate::env::EnvRef) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"tried to flatten recursive array")])
}

fn array_enumerator(env: crate::env::EnvRef, array: *mut c_void, name: &CStr, sized: bool) -> RubyResult<Value> {
    let size = if sized { Some(array_size_block as crate::block::NativeBlockBody) } else { None };
    crate::block::sized_enumerator(env, Value::from_bits(array as u64), name, &[], size, Value::NIL)
}

extern "C" fn array_size_block(_: crate::env::EnvRef, array: Value, _: Value, payload: &mut u64) -> Status {
    let length = Gc::<ArrayObject>::from_value(array).map_or(0, |handle| handle.len());
    *payload = Value::from_nonnegative_fixnum(length).to_bits();
    Status::Ok
}

// Appends one joined element, converted with to_str, after checking its
// encoding against what's been joined so far.
fn array_join_append(env: crate::env::EnvRef, output: Value, item: Value, first: bool) -> RubyResult<()> {
    let element = crate::value::coerce_value(env, item, crate::value::ValueConversion::String)?;
    let (string, element) = (output.to_bits() as *mut c_void, element.to_bits() as *mut c_void);
    if first {
        crate::string_object::set_encoding(string, crate::string_object::string_encoding(element));
    } else {
        let encoding = crate::string_object::nat_rust_compatible_string_encoding(env, string, element)? as *mut c_void;
        crate::string_object::set_encoding(string, encoding);
    }
    crate::string_object::append_distinct_string(string, element)?;
    Ok(())
}

// How Array#inspect shows an element: inspect, or to_s when inspect doesn't
// give a String, or a #<Class:0x...> fallback.
fn array_inspect_item(env: crate::env::EnvRef, item: Value) -> RubyResult<Value> {
    let mut rendered = crate::send_with_arguments(env, item, c"inspect", &[])?;
    if !crate::object::is_string(rendered) && crate::responds_to(env, rendered, c"to_s")? {
        rendered = crate::send_with_arguments(env, item, c"to_s", &[])?;
    }
    if !crate::object::is_string(rendered) {
        return crate::kernel_module::default_inspect(env, rendered);
    }
    Ok(rendered)
}

// Array.new(size) { } with a size and a default warns when verbose.
fn array_warn_unused_initialize_block(env: crate::env::EnvRef) -> RubyResult<u64> {
    crate::errors::verbose_warn(env, &[crate::errors::Part::Text(b"given block not used")]).map(|_| 0)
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
