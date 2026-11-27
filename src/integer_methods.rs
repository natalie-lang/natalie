use crate::{
    arithmetic_sequence_object::finite_float_count, array_object::array_pair, box_complex, box_rational, coerce_operands, numeric_double, send_operation, try_coerce_operands,
    float_object::{box_float, compare_float_and_integer, float_divmod_numbers, float_domain_error, float_operand, float_power_numbers, float_to_integer, BinaryFraction},
    string_object::{nat_rust_ascii_encoding, nat_rust_binary_encoding, resolve_string_encoding, write_utf8_character},
    range_object::range_endpoints, rational_object::rational_parts, read_outcome, read_value_outcome, write_value_outcome, zero_division, Block, NumericComparison, RubyResult, Status, Value,
    value::{coerce_value, ValueConversion},
};
use core::cmp::Ordering;
use core::ffi::{c_int, c_void, CStr};
use core::mem::size_of;
use core::ptr::null_mut;

#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerIteration {
    Times,
    Upto,
    Downto,
}

enum Endpoint {
    Integer(Value),
    Unbounded,
    Empty,
    Dynamic(Value),
}

extern "C" {
    fn floor(value: f64) -> f64;
    fn ceil(value: f64) -> f64;
    fn abort() -> !;
}

impl IntegerIteration {
    fn descending(self) -> bool {
        matches!(self, Self::Downto)
    }

    fn start(self, receiver: Value) -> Value {
        if matches!(self, Self::Times) { Value::from_fixnum(0) } else { receiver }
    }

    fn past_integer(self, order: Ordering) -> bool {
        match self {
            Self::Times => order != Ordering::Less,
            Self::Upto => order == Ordering::Greater,
            Self::Downto => order == Ordering::Less,
        }
    }

    fn endpoint(
        self, env: *mut c_void, receiver: Value, value: Value, sizing: bool, native_exception: *mut c_void,
    ) -> RubyResult<Endpoint> {
        if matches!(self, Self::Times) {
            return Ok(Endpoint::Integer(receiver));
        }
        if value.as_fixnum().is_some() || unsafe { crate::object::is_integer(value) } {
            return Ok(Endpoint::Integer(value));
        }
        let Some(number) = float_operand(value) else {
            let Some((numerator, denominator)) = rational_parts(value) else {
                return Ok(Endpoint::Dynamic(value));
            };
            let mode = if self.descending() { DecimalRounding::Ceil } else { DecimalRounding::Floor };
            let integral = mode.round_quotient(numerator, denominator, native_exception)?;
            return Ok(Endpoint::Integer(integral));
        };
        if number.is_nan() {
            if sizing {
                float_domain_error(env, number, native_exception)?;
            }
            return Ok(Endpoint::Unbounded);
        }
        if number.is_infinite() {
            return Ok(if number.is_sign_negative() == self.descending() { Endpoint::Unbounded } else { Endpoint::Empty });
        }
        let integral = if self.descending() { unsafe { ceil(number) } } else { unsafe { floor(number) } };
        Ok(Endpoint::Integer(float_to_integer(env, integral, native_exception)?))
    }
}

pub(crate) fn compare_integers(left: Value, right: Value) -> Ordering {
    if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
        return left.cmp(&right);
    }
    crate::bignum::compare(left, right).cmp(&0)
}

fn step_integer(current: Value, offset: i32, native_exception: *mut c_void) -> RubyResult<Value> {
    if let Some(number) = current.as_fixnum() {
        let next = number.wrapping_add(i64::from(offset));
        if (-(1i64 << 62)..(1i64 << 62)).contains(&next) {
            return Ok(Value::from_fixnum(next));
        }
    }
    let _ = native_exception;
    Ok(crate::bignum::arithmetic(current, Value::from_fixnum(i64::from(offset)), crate::bignum::Arithmetic::Add))
}

fn past_dynamic(
    env: *mut c_void, current: Value, endpoint: Value, mode: IntegerIteration, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_integer_iteration_past_endpoint(env, current, endpoint, mode.descending(), native_exception, &mut detail)
    };
    Ok(read_outcome(status, detail)? != 0)
}

fn iterate_integer(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if block.is_null() {
        let (method, size): (&CStr, crate::block::NativeBlockBody) = match mode {
            IntegerIteration::Times => (c"times", times_size_block),
            IntegerIteration::Upto => (c"upto", upto_size_block),
            IntegerIteration::Downto => (c"downto", downto_size_block),
        };
        let arguments: &[Value] = if matches!(mode, IntegerIteration::Times) { &[] } else { core::slice::from_ref(&limit) };
        return crate::block::sized_enumerator(env, receiver, method, arguments, Some(size), limit, native_exception);
    }

    let endpoint = mode.endpoint(env, receiver, limit, false, native_exception)?;
    let mut block = unsafe { Block::new(env, block, native_exception) };
    let mut current = mode.start(receiver);
    let offset = if mode.descending() { -1 } else { 1 };
    loop {
        match endpoint {
            Endpoint::Integer(value) => {
                let order = compare_integers(current, value);
                if mode.past_integer(order) {
                    break;
                }
                block.run(&[current])?;
                if order == Ordering::Equal {
                    break;
                }
            },
            Endpoint::Empty => break,
            Endpoint::Unbounded => { block.run(&[current])?; },
            Endpoint::Dynamic(value) => {
                if past_dynamic(env, current, value, mode, native_exception)? {
                    break;
                }
                block.run(&[current])?;
            },
        }
        current = step_integer(current, offset, native_exception)?;
    }
    Ok(receiver)
}

fn iteration_size(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let start = mode.start(receiver);
    if !matches!(mode, IntegerIteration::Times) {
        if let Some(endpoint) = float_operand(limit).filter(|value| value.is_finite()) {
            let Some(start) = integer_float(start) else { unsafe { abort() } };
            let step = if mode.descending() { -1.0 } else { 1.0 };
            let size = finite_float_count(start, endpoint, step, false);
            return if size.is_infinite() {
                box_float(size, native_exception)
            } else {
                float_to_integer(env, size, native_exception)
            };
        }
    }
    match mode.endpoint(env, receiver, limit, true, native_exception)? {
        Endpoint::Integer(endpoint) if mode.past_integer(compare_integers(start, endpoint)) => Ok(Value::from_fixnum(0)),
        Endpoint::Integer(_) if matches!(mode, IntegerIteration::Times) => Ok(receiver),
        Endpoint::Integer(endpoint) => {
            let (low, high) = if mode.descending() { (endpoint, start) } else { (start, endpoint) };
            if let (Some(low), Some(high)) = (low.as_fixnum(), high.as_fixnum()) {
                let size = i128::from(high).wrapping_sub(i128::from(low)).wrapping_add(1);
                if size < (1i128 << 62) {
                    return Ok(Value::from_fixnum(size as i64));
                }
            }
            let span = crate::bignum::arithmetic(high, low, crate::bignum::Arithmetic::Subtract);
            Ok(crate::bignum::arithmetic(span, Value::from_fixnum(1), crate::bignum::Arithmetic::Add))
        },
        Endpoint::Unbounded => box_float(f64::INFINITY, native_exception),
        Endpoint::Empty => Ok(Value::from_fixnum(0)),
        Endpoint::Dynamic(endpoint) => {
            if past_dynamic(env, start, endpoint, mode, native_exception)? {
                return Ok(Value::from_fixnum(0));
            }
            let mut detail = 0;
            let status = unsafe {
                nat_rust_integer_iteration_dynamic_size(env, start, endpoint, mode.descending(), native_exception, &mut detail)
            };
            read_value_outcome(status, detail)
        },
    }
}

/// # Safety
///
/// The caller supplies a live Integer, environment, endpoint and optional
/// block, a valid iteration tag, and two writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_iterate_integer(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(iterate_integer(env, receiver, limit, mode, block, native_exception), payload) }
}

/// # Safety
///
/// The captured Integer and endpoint must be live. The iteration tag and
/// both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_iteration_size(
    env: *mut c_void, receiver: Value, limit: Value, mode: IntegerIteration,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(iteration_size(env, receiver, limit, mode, native_exception), payload) }
}

// Use a table for variable powers of two. The object-only debug build
// cannot link the precondition checks emitted by Rust's variable shifts.
pub(crate) const BINARY_SCALES: [u64; 63] = {
    let mut scales = [1; 63];
    let mut index = 1;
    while index < scales.len() {
        scales[index] = scales[index - 1] << 1;
        index += 1;
    }
    scales
};


// Keep the ABI tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerBits {
    And,
    Or,
    Xor,
    Complement,
    Left,
    Right,
    Length,
    Size,
    All,
    Any,
    None,
    Even,
    Odd,
    Zero,
}


extern "C" {
}

pub(crate) fn is_integer(value: Value) -> bool {
    value.as_fixnum().is_some() || unsafe { crate::object::is_integer(value) }
}

// Borrows an immutable magnitude until the operation finishes reading it.
// Calls into Ruby and allocations that can run the collector happen outside that read.
enum BitWords {
    Fixnum(i64),
    Magnitude { words: *const u32, count: usize, negative: bool, borrow: bool },
}

impl BitWords {
    fn new(number: Value) -> Self {
        if let Some(number) = number.as_fixnum() {
            return Self::Fixnum(number);
        }
        let mut count = 0;
        let mut negative = false;
        let words = unsafe { crate::bignum::nat_rust_bignum_words(number, &mut count, &mut negative) };
        Self::Magnitude { words, count, negative, borrow: negative }
    }

    fn len(&self) -> usize {
        match self {
            Self::Fixnum(_) => 2,
            Self::Magnitude { count, .. } => *count,
        }
    }

    fn extension(&self) -> u32 {
        let negative = match self {
            Self::Fixnum(number) => *number < 0,
            Self::Magnitude { negative, .. } => *negative,
        };
        if negative { u32::MAX } else { 0 }
    }

    // Read in order from the least significant word so the borrow from
    // magnitude minus one passes through lower zero words.
    fn next_word(&mut self, index: usize) -> u32 {
        match self {
            Self::Fixnum(number) => {
                if index == 0 { *number as u32 } else if index == 1 { (*number >> 32) as u32 } else { self.extension() }
            }
            Self::Magnitude { words, count, negative, borrow } => {
                if index >= *count {
                    return self.extension();
                }
                let word = unsafe { words.add(index).read() };
                if !*negative {
                    return word;
                }
                let (word, remaining_borrow) = word.overflowing_sub(u32::from(*borrow));
                *borrow = remaining_borrow;
                !word
            }
        }
    }
}

// The input is a positive denominator and the decimal precision is
// at least its bit length, so only the prime factors matter.
pub(crate) fn has_terminating_decimal(
    env: *mut c_void, denominator: Value, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut words = BitWords::new(denominator);
    let mut index = 0usize;
    let trailing = loop {
        let word = words.next_word(index);
        if word != 0 {
            break (index as i64).wrapping_mul(32).wrapping_add(i64::from(word.trailing_zeros()));
        }
        index = index.wrapping_add(1);
    };
    let mut odd = integer_shift(env, denominator, Value::from_fixnum(trailing), false, native_exception)?;
    let five = Value::from_fixnum(5);
    while odd.as_fixnum() != Some(1) {
        let (quotient, _, inexact) = truncated_division(odd, five, true, false, native_exception)?;
        if inexact {
            return Ok(false);
        }
        odd = quotient;
    }
    Ok(true)
}

impl IntegerBits {
    fn method(self) -> &'static CStr {
        match self {
            Self::And => c"&",
            Self::Or => c"|",
            Self::Xor => c"^",
            _ => unsafe { abort() },
        }
    }

    fn binary(self, env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if !is_integer(right) {
            let original = right;
            coerce_operands(env, &mut left, &mut right, native_exception)?;
            if !is_integer(left) {
                return bitwise_delegate(env, left, right, self.method(), original, native_exception);
            }
            if !is_integer(right) {
                return integer_coercion_error(env, right, native_exception);
            }
        }

        self.combine(env, left, right, native_exception)
    }

    fn apply(self, left: u64, right: u64) -> u64 {
        match self {
            Self::And => left & right,
            Self::Or => left | right,
            Self::Xor => left ^ right,
            Self::Complement => !left,
            _ => unsafe { abort() },
        }
    }

    fn combine(self, env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
            return Ok(Value::from_fixnum(self.apply(left as u64, right as u64) as i64));
        }

        let mut left_words = BitWords::new(left);
        let mut right_words = BitWords::new(right);
        let count = left_words.len().max(right_words.len());
        // A negative result with all zero words needs one more magnitude word.
        let capacity = count.wrapping_add(1);
        if capacity > c_int::MAX as usize {
            return integer_error(env, c"RangeError", c"integer bit width too big", native_exception);
        }
        let allocation = allocate_integer_words(env, capacity, native_exception)?;
        let output = allocation.0.cast::<u32>();
        let negative = self.apply(u64::from(left_words.extension()), u64::from(right_words.extension())) as u32 != 0;
        let mut carry = negative;
        let mut index = 0;
        while index < count {
            let mut word = self.apply(u64::from(left_words.next_word(index)), u64::from(right_words.next_word(index))) as u32;
            if negative {
                (word, carry) = (!word).overflowing_add(u32::from(carry));
            }
            unsafe { output.add(index).write(word) };
            index = index.wrapping_add(1);
        }
        if carry {
            unsafe { output.add(index).write(1) };
            index = index.wrapping_add(1);
        }
        // Keep the tagged operands live through the raw word reads.
        core::hint::black_box((left, right));
        box_integer_words(output, index as c_int, negative, native_exception)
    }

    fn mask_test(self, value: Value, mask: Value) -> Value {
        let needs_all_bits = matches!(self, Self::All);
        let decisive = |word, mask| {
            let intersection = word & mask;
            if needs_all_bits { intersection != mask } else { intersection != 0 }
        };
        let found = match (value.as_fixnum(), mask.as_fixnum()) {
            (Some(value), Some(mask)) => decisive(value as u64, mask as u64),
            _ => {
                let mut value_words = BitWords::new(value);
                let mut mask_words = BitWords::new(mask);
                let count = value_words.len().max(mask_words.len());
                let mut index = 0;
                let mut found = decisive(u64::from(value_words.extension()), u64::from(mask_words.extension()));
                while !found && index < count {
                    found = decisive(u64::from(value_words.next_word(index)), u64::from(mask_words.next_word(index)));
                    index = index.wrapping_add(1);
                }
                core::hint::black_box((value, mask));
                found
            }
        };
        Value::from_bool(found == matches!(self, Self::Any))
    }

    fn width(self, value: Value) -> Value {
        if let Some(number) = value.as_fixnum() {
            let width = if matches!(self, Self::Size) {
                core::mem::size_of::<i64>() as u32
            } else {
                let magnitude = if number < 0 { !number } else { number };
                64u32.wrapping_sub(magnitude.leading_zeros())
            };
            return Value::from_fixnum(i64::from(width));
        }
        let mut negative_power_of_two = false;
        let correction = if matches!(self, Self::Length) { &mut negative_power_of_two } else { core::ptr::null_mut() };
        let (width, power_of_two) = crate::bignum::magnitude_bits(value);
        if !correction.is_null() {
            unsafe { correction.write(power_of_two) };
        }
        let width = if matches!(self, Self::Size) { u64::from(width).wrapping_add(7) / 8 } else { u64::from(width).wrapping_sub(u64::from(negative_power_of_two)) };
        Value::from_fixnum(width as i64)
    }
}

fn shifted_fixnum(number: i64, distance: u64, left: bool) -> Option<Value> {
    let factor = BINARY_SCALES.get(distance as usize).copied();
    if left {
        let wide = i128::from(number).wrapping_mul(i128::from(factor?));
        return fixnum_if_in_range(wide);
    }
    let extension = if number < 0 { -1 } else { 0 };
    let Some(factor) = factor else { return Some(Value::from_fixnum(extension)) };
    // Divide the unsigned bits that differ from the infinite sign bits.
    let magnitude = ((number ^ extension) as u64).checked_div(factor)?;
    Some(Value::from_fixnum((magnitude as i64) ^ extension))
}

fn allocate_integer_words(env: *mut c_void, capacity: usize, native_exception: *mut c_void) -> RubyResult<IntegerScratch> {
    let allocation = IntegerScratch(unsafe { malloc(capacity.wrapping_mul(size_of::<u32>())) }.cast());
    if allocation.0.is_null() {
        return integer_error(env, c"NoMemoryError", c"unable to allocate Integer words", native_exception);
    }
    Ok(allocation)
}

fn box_integer_words(words: *const u32, count: c_int, negative: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let _ = native_exception;
    Ok(crate::bignum::Owned::from_words(words, count as usize, negative).into_value())
}

pub fn box_integer_magnitude(magnitude: u64, negative: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    const LARGEST_FIXNUM: u64 = (1 << 62) - 1;
    if magnitude <= LARGEST_FIXNUM {
        let number = magnitude as i64;
        return Ok(Value::from_fixnum(if negative { number.wrapping_neg() } else { number }));
    }
    if negative && magnitude == LARGEST_FIXNUM + 1 {
        return Ok(Value::from_fixnum(i64::MIN >> 1));
    }
    let words = [magnitude as u32, (magnitude >> 32) as u32];
    box_integer_words(words.as_ptr(), 2, negative, native_exception)
}

fn shift_integer_words(
    env: *mut c_void, value: Value, distance: u64, left: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let immediate;
    let (words, count, negative) = if let Some(number) = value.as_fixnum() {
        let magnitude = number.unsigned_abs();
        let high = (magnitude >> 32) as u32;
        immediate = [magnitude as u32, high];
        (immediate.as_ptr(), if high == 0 { 1 } else { 2 }, number < 0)
    } else {
        let mut count = 0;
        let mut negative = false;
        let words = unsafe { crate::bignum::nat_rust_bignum_words(value, &mut count, &mut negative) };
        (words, count, negative)
    };

    let word_distance = distance / 32;
    if !left && word_distance >= count as u64 {
        return Ok(Value::from_fixnum(if negative { -1 } else { 0 }));
    }
    let capacity = nat_rust_shift_word_capacity(count, distance, left, negative);
    if capacity < 0 {
        return shift_width_error(env, native_exception);
    }
    let allocation = allocate_integer_words(env, capacity as usize, native_exception)?;
    let output = allocation.0.cast::<u32>();
    let written = unsafe { nat_rust_shift_words(words, count, distance, left, negative, output) };
    core::hint::black_box(value);
    box_integer_words(output, written, negative, native_exception)
}

fn nat_rust_shift_word_capacity(count: usize, distance: u64, left: bool, negative: bool) -> c_int {
    let whole = distance / 32;
    // Reserve an extra word for a left-shift carry or a negative
    // right shift whose rounding increment overflows the high word.
    let capacity = if left {
        (count as u64).checked_add(whole).and_then(|count| count.checked_add(1))
    } else {
        Some((count as u64).saturating_sub(whole).wrapping_add(u64::from(negative)).max(1))
    };
    capacity.and_then(|count| c_int::try_from(count).ok()).unwrap_or(-1)
}

/// # Safety
///
/// Both buffers must be live and disjoint. The input must have a normalized
/// nonzero magnitude. The output must have the calculated word capacity.
unsafe fn nat_rust_shift_words(
    words: *const u32, count: usize, distance: u64, left: bool, negative: bool, output: *mut u32,
) -> c_int {
    let whole = distance / 32;
    let scale = binary_scale((distance % 32) as usize);
    if left {
        let whole = whole as usize;
        let mut index = 0usize;
        while index < whole {
            unsafe { output.add(index).write(0) };
            index = index.wrapping_add(1);
        }
        let mut carry = 0;
        let mut index = 0usize;
        while index < count {
            let word = u64::from(unsafe { words.add(index).read() }).wrapping_mul(scale) | carry;
            unsafe { output.add(whole.wrapping_add(index)).write(word as u32) };
            carry = word >> 32;
            index = index.wrapping_add(1);
        }
        let written = whole.wrapping_add(count);
        if carry != 0 {
            unsafe { output.add(written).write(carry as u32) };
            return written.wrapping_add(1) as c_int;
        }
        return written as c_int;
    }

    if whole >= count as u64 {
        if negative {
            unsafe { output.write(1) };
            return 1;
        }
        return 0;
    }
    let whole = whole as usize;
    // For a negative number, floor division differs from merely shifting
    // its magnitude when any discarded bit was set.
    let mut carry = false;
    if negative {
        carry = u64::from(unsafe { words.add(whole).read() }) & scale.wrapping_sub(1) != 0;
        let mut index = 0usize;
        while !carry && index < whole {
            carry = unsafe { words.add(index).read() } != 0;
            index = index.wrapping_add(1);
        }
    }
    let mut index = whole;
    while index < count {
        let next = index.wrapping_add(1);
        let low = u64::from(unsafe { words.add(index).read() });
        let high = if next < count { u64::from(unsafe { words.add(next).read() }) } else { 0 };
        let Some(word) = ((high << 32) | low).checked_div(scale) else { unsafe { abort() } };
        let (word, next_carry) = (word as u32).overflowing_add(u32::from(carry));
        unsafe { output.add(index.wrapping_sub(whole)).write(word) };
        carry = next_carry;
        index = next;
    }
    let written = count.wrapping_sub(whole);
    if carry {
        unsafe { output.add(written).write(1) };
        return written.wrapping_add(1) as c_int;
    }
    written as c_int
}

fn integer_index(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    coerce_value(env, value, ValueConversion::Integer, native_exception)
}

fn shift_width_error(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { integer_shift_too_wide(env, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn integer_shift(
    env: *mut c_void, value: Value, arg: Value, left: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let count = integer_index(env, arg, native_exception)?;
    if value.as_fixnum() == Some(0) || count.as_fixnum() == Some(0) {
        return Ok(value);
    }

    let zero = Value::from_fixnum(0);
    let left = left != (compare_integers(count, zero) == Ordering::Less);
    if let Some(distance) = count.as_fixnum().map(i64::unsigned_abs) {
        if let Some(result) = value.as_fixnum().and_then(|number| shifted_fixnum(number, distance, left)) {
            return Ok(result);
        }
        if !left || distance < (1u64 << 32) {
            return shift_integer_words(env, value, distance, left, native_exception);
        }
    } else if !left {
        return Ok(Value::from_fixnum(if compare_integers(value, zero) == Ordering::Less { -1 } else { 0 }));
    }

    shift_width_error(env, native_exception)
}

fn integer_bits(
    env: *mut c_void, value: Value, operand: Value, operation: IntegerBits, native_exception: *mut c_void,
) -> RubyResult<Value> {
    match operation {
        IntegerBits::And | IntegerBits::Or | IntegerBits::Xor => operation.binary(env, value, operand, native_exception),
        IntegerBits::Length | IntegerBits::Size => Ok(operation.width(value)),
        IntegerBits::Left | IntegerBits::Right => integer_shift(env, value, operand, matches!(operation, IntegerBits::Left), native_exception),
        IntegerBits::Complement => operation.combine(env, value, Value::from_fixnum(0), native_exception),
        IntegerBits::All | IntegerBits::Any | IntegerBits::None => {
            let mask = integer_index(env, operand, native_exception)?;
            Ok(operation.mask_test(value, mask))
        }
        IntegerBits::Even | IntegerBits::Odd => Ok(Value::from_bool(exponent_bit(value, 0) == matches!(operation, IntegerBits::Odd))),
        IntegerBits::Zero => Ok(Value::from_bool(value.as_fixnum() == Some(0))),
    }
}

/// # Safety
///
/// The receiver is a live Integer, and the environment and operand must
/// remain live through dispatch. The tag and both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_bits(
    env: *mut c_void, value: Value, operand: Value, operation: IntegerBits, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_bits(env, value, operand, operation, native_exception), payload) }
}

fn fixnum_if_in_range(value: i128) -> Option<Value> {
    (-(1i128 << 62)..(1i128 << 62)).contains(&value).then(|| Value::from_fixnum(value as i64))
}

// Keep the ABI tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum IntegerArithmetic {
    Add,
    Subtract,
    Multiply,
    Negate,
    Absolute,
    Successor,
    Predecessor,
    Divide,
    Modulo,
    Divmod,
}

extern "C" {
}

pub(crate) fn truncated_division(
    left: Value, right: Value, want_quotient: bool, want_remainder: bool, native_exception: *mut c_void,
) -> RubyResult<(Value, Value, bool)> {
    if let (Some(dividend), Some(divisor)) = (left.as_fixnum(), right.as_fixnum()) {
        let Some(remainder) = dividend.checked_rem(divisor) else { unsafe { abort() } };
        let quotient = if want_quotient {
            dividend.checked_div(divisor).and_then(|number| fixnum_if_in_range(i128::from(number)))
        } else {
            Some(Value::NIL)
        };
        if let Some(quotient) = quotient {
            return Ok((quotient, Value::from_fixnum(remainder), remainder != 0));
        }
    }

    let mut quotient = Value::NIL;
    let mut remainder = Value::NIL;
    let _ = native_exception;
    let (whole, rest) = crate::bignum::truncated_divmod(left, right);
    if want_quotient {
        quotient = whole;
    }
    if want_remainder {
        remainder = rest;
    }
    Ok((quotient, remainder, rest.as_fixnum() != Some(0)))
}

impl IntegerArithmetic {
    fn method(self) -> &'static CStr {
        match self {
            Self::Add => c"+",
            Self::Subtract => c"-",
            Self::Multiply => c"*",
            Self::Divide => c"/",
            Self::Modulo => c"%",
            Self::Divmod => c"divmod",
            _ => unsafe { abort() },
        }
    }

    pub(crate) fn integral(self, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if let (Some(left), Some(right)) = (left.as_fixnum(), right.as_fixnum()) {
            let left = i128::from(left);
            let right = i128::from(right);
            let result = match self {
                Self::Add => left.wrapping_add(right),
                Self::Subtract => left.wrapping_sub(right),
                Self::Multiply => left.wrapping_mul(right),
                _ => unsafe { abort() },
            };
            if let Some(result) = fixnum_if_in_range(result) {
                return Ok(result);
            }
        }
        if matches!(self, Self::Multiply) && (left.as_fixnum() == Some(0) || right.as_fixnum() == Some(0)) {
            return Ok(Value::from_fixnum(0));
        }

        let _ = native_exception;
        let operation = match self {
            Self::Add => crate::bignum::Arithmetic::Add,
            Self::Subtract => crate::bignum::Arithmetic::Subtract,
            Self::Multiply => crate::bignum::Arithmetic::Multiply,
            _ => unsafe { abort() },
        };
        Ok(crate::bignum::arithmetic(left, right, operation))
    }

    fn float_result(self, env: *mut c_void, left: Value, right: f64, native_exception: *mut c_void) -> RubyResult<Value> {
        let Some(left) = integer_float(left) else { unsafe { abort() } };
        let result = match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => left / right,
            Self::Modulo | Self::Divmod => {
                return float_divmod_numbers(env, left, right, matches!(self, Self::Divmod), native_exception);
            }
            _ => unsafe { abort() },
        };
        box_float(result, native_exception)
    }

    fn division_result(self, quotient: Value, remainder: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        match self {
            Self::Divide => Ok(quotient),
            Self::Modulo => Ok(remainder),
            Self::Divmod => array_pair(quotient, remainder, native_exception),
            _ => unsafe { abort() },
        }
    }

    fn divide_integers(self, env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let zero = Value::from_fixnum(0);
        let divisor_order = compare_integers(right, zero);
        if divisor_order == Ordering::Equal {
            return zero_division(env, native_exception);
        }

        let want_quotient = !matches!(self, Self::Modulo);
        let want_remainder = !matches!(self, Self::Divide);
        let (mut quotient, mut remainder, remainder_nonzero) =
            truncated_division(left, right, want_quotient, want_remainder, native_exception)?;
        if remainder_nonzero && (compare_integers(left, zero) == Ordering::Less) != (divisor_order == Ordering::Less) {
            if want_quotient {
                quotient = Self::Subtract.integral(quotient, Value::from_fixnum(1), native_exception)?;
            }
            if want_remainder {
                remainder = Self::Add.integral(remainder, right, native_exception)?;
            }
        }
        self.division_result(quotient, remainder, native_exception)
    }

    fn integer_result(
        self, env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        match self {
            Self::Divide | Self::Modulo | Self::Divmod => self.divide_integers(env, left, right, native_exception),
            _ => self.integral(left, right, native_exception),
        }
    }

    fn binary(self, env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        if is_integer(right) {
            return self.integer_result(env, left, right, native_exception);
        }
        if let Some(right) = float_operand(right) {
            return self.float_result(env, left, right, native_exception);
        }
        coerce_operands(env, &mut left, &mut right, native_exception)?;
        if !is_integer(left) {
            return send_operation(env, left, self.method(), right, native_exception);
        }
        if is_integer(right) {
            return self.integer_result(env, left, right, native_exception);
        }
        if let Some(right) = float_operand(right) {
            return self.float_result(env, left, right, native_exception);
        }
        integer_coercion_error(env, right, native_exception)
    }
}

fn integer_absolute(number: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    if compare_integers(number, zero) == Ordering::Less {
        IntegerArithmetic::Subtract.integral(zero, number, native_exception)
    } else {
        Ok(number)
    }
}

pub(crate) fn integer_arithmetic(
    env: *mut c_void, left: Value, right: Value, operation: IntegerArithmetic, native_exception: *mut c_void,
) -> RubyResult<Value> {
    use IntegerArithmetic::*;
    let zero = Value::from_fixnum(0);
    match operation {
        Add | Subtract | Multiply | Divide | Modulo | Divmod => operation.binary(env, left, right, native_exception),
        Successor => step_integer(left, 1, native_exception),
        Predecessor => step_integer(left, -1, native_exception),
        Absolute => integer_absolute(left, native_exception),
        Negate => Subtract.integral(zero, left, native_exception),
    }
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and operand must
/// remain live through dispatch, with a valid tag and writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_arithmetic(
    env: *mut c_void, left: Value, right: Value, operation: IntegerArithmetic, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_arithmetic(env, left, right, operation, native_exception), payload) }
}

extern "C" {
}

fn compare_integer(
    env: *mut c_void, mut left: Value, mut right: Value, comparison: NumericComparison, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if is_integer(right) {
        return Ok(comparison.result(Some(compare_integers(left, right))));
    }
    if let Some(number) = float_operand(right) {
        let order = compare_float_and_integer(number, left, native_exception)?.map(Ordering::reverse);
        return Ok(comparison.result(order));
    }
    if matches!(comparison, NumericComparison::Equal) {
        let equal = send_operation(env, right, comparison.method(), left, native_exception)?;
        return Ok(Value::from_bool(equal.is_truthy()));
    }

    if try_coerce_operands(env, &mut left, &mut right, true, native_exception)? {
        return send_operation(env, left, comparison.method(), right, native_exception);
    }
    if matches!(comparison, NumericComparison::Order) {
        return Ok(Value::NIL);
    }

    let mut detail = 0;
    let status = unsafe { nat_rust_integer_comparison_error(env, right, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and operand must
/// remain live through dispatch, with a valid tag and writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_integer(
    env: *mut c_void, left: Value, right: Value, comparison: NumericComparison, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(compare_integer(env, left, right, comparison, native_exception), payload) }
}

extern "C" {
}

pub fn integer_error<T>(
    env: *mut c_void, error: &CStr, message: &CStr, native_exception: *mut c_void,
) -> RubyResult<T> {
    crate::errors::raise(env, error, &[crate::errors::Part::CText(message)], native_exception)
}

/// Converts a value with Ruby's implicit Integer conversion (`to_int`) to an
/// i64, raising RangeError when it doesn't fit.
pub(crate) fn integer_to_i64(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer, native_exception)?;
    if let Some(number) = integer.as_fixnum() {
        return Ok(number);
    }
    let negative = compare_integers(integer, Value::from_fixnum(0)) == Ordering::Less;
    let bits = magnitude_bits(integer);
    let mut magnitude: u64 = 0;
    if bits <= 64 {
        let mut index = bits;
        while index > 0 {
            index = index.wrapping_sub(1);
            magnitude = magnitude.wrapping_mul(2) | magnitude_bit(integer, index) as u64;
        }
    }
    let limit = if negative { 1u64 << 63 } else { (1u64 << 63).wrapping_sub(1) };
    if bits > 64 || magnitude > limit {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", native_exception);
    }
    Ok(if negative { (magnitude as i64).wrapping_neg() } else { magnitude as i64 })
}

pub(crate) fn magnitude_bits(value: Value) -> u32 {
    if let Some(number) = value.as_fixnum() {
        return 64u32.wrapping_sub(number.unsigned_abs().leading_zeros());
    }
    crate::bignum::magnitude_bits(value).0
}

pub(crate) fn magnitude_bit(value: Value, index: u32) -> bool {
    exponent_bit(value, index)
}

fn exponent_bit(exponent: Value, index: u32) -> bool {
    if let Some(number) = exponent.as_fixnum() {
        return BINARY_SCALES.get(index as usize).is_some_and(|mask| number as u64 & mask != 0);
    }
    crate::bignum::magnitude_bit(exponent, index)
}

fn power_decimal_width(env: *mut c_void, base: Value, native_exception: *mut c_void) -> RubyResult<u64> {
    if let Some(number) = base.as_fixnum() {
        let mut width: u64 = if number < 0 { 2 } else { 1 };
        let mut magnitude = number.unsigned_abs();
        while magnitude >= 10 {
            magnitude /= 10;
            width = width.wrapping_add(1);
        }
        return Ok(width);
    }

    with_integer_text(env, base, 10, native_exception, |_, length| Ok(length as u64))
}

pub(crate) fn integral_power(env: *mut c_void, mut base: Value, exponent: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if exponent.as_fixnum() == Some(0) {
        return Ok(one);
    }
    if exponent.as_fixnum() == Some(1) {
        return Ok(base);
    }

    let reciprocal = compare_integers(exponent, zero) == Ordering::Less;
    match base.as_fixnum() {
        Some(0) if reciprocal => return zero_division(env, native_exception),
        Some(0 | 1) => return Ok(base),
        Some(-1) => return Ok(if exponent_bit(exponent, 0) { base } else { one }),
        _ => {}
    }

    // Keep Natalie's decimal-width limit for exact powers and apply it to
    // the denominator of a reciprocal as well.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let magnitude = exponent.as_fixnum().map(i64::unsigned_abs);
    let magnitude = match magnitude {
        Some(magnitude) if magnitude <= LIMIT => magnitude,
        _ => return integer_error(env, c"ArgumentError", c"exponent is too large", native_exception),
    };
    let width = power_decimal_width(env, base, native_exception)?;
    if !matches!(width.checked_mul(magnitude), Some(size) if size <= LIMIT) {
        return integer_error(env, c"ArgumentError", c"exponent is too large", native_exception);
    }

    let mut numerator = one;
    if reciprocal && compare_integers(base, zero) == Ordering::Less {
        base = IntegerArithmetic::Subtract.integral(zero, base, native_exception)?;
        if magnitude & 1 != 0 {
            numerator = Value::NEGATIVE_ONE;
        }
    }

    let mut remaining = magnitude;
    let mut result = one;
    while remaining != 0 {
        if remaining & 1 != 0 {
            result = IntegerArithmetic::Multiply.integral(result, base, native_exception)?;
        }
        remaining >>= 1;
        if remaining != 0 {
            base = IntegerArithmetic::Multiply.integral(base, base, native_exception)?;
        }
    }
    if reciprocal { box_rational(numerator, result, native_exception) } else { Ok(result) }
}

pub(crate) fn decimal_power(env: *mut c_void, digits: u64, native_exception: *mut c_void) -> RubyResult<Value> {
    let Some(exponent) = fixnum_if_in_range(i128::from(digits)) else {
        return integer_error(env, c"ArgumentError", c"exponent is too large", native_exception);
    };
    integral_power(env, Value::from_fixnum(10), exponent, native_exception)
}

fn modular_power(
    env: *mut c_void, base: Value, exponent: Value, modulus: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if !is_integer(exponent) {
        return integer_error(env, c"TypeError", c"Integer#pow() 2nd argument not allowed unless a 1st argument is integer", native_exception);
    }
    if compare_integers(exponent, zero) == Ordering::Less {
        return integer_error(env, c"RangeError", c"Integer#pow() 1st argument cannot be negative when 2nd argument specified", native_exception);
    }
    if !is_integer(modulus) {
        return integer_error(env, c"TypeError", c"Integer#pow() 2nd argument not allowed unless all arguments are integers", native_exception);
    }

    // Ruby returns immediately for a zero base and a positive exponent.
    if base.as_fixnum() == Some(0) && exponent.as_fixnum() != Some(0) {
        return Ok(zero);
    }
    if modulus.as_fixnum() == Some(0) {
        return zero_division(env, native_exception);
    }
    if matches!(modulus.as_fixnum(), Some(-1 | 1)) {
        return Ok(zero);
    }

    let negative_modulus = compare_integers(modulus, zero) == Ordering::Less;
    let modulus = if negative_modulus {
        IntegerArithmetic::Subtract.integral(zero, modulus, native_exception)?
    } else {
        modulus
    };
    // Keep intermediate powers in [0, |modulus|) and give the final
    // remainder the divisor's sign.
    let reduce = |value| IntegerArithmetic::Modulo.divide_integers(env, value, modulus, native_exception);
    let mut result = one;
    let mut factor = if exponent.as_fixnum() == Some(0) { one } else { reduce(base)? };
    if factor.as_fixnum() == Some(0) {
        return Ok(factor);
    }
    let bit_count = magnitude_bits(exponent);
    let multiply_reduced = |left, right| {
        reduce(IntegerArithmetic::Multiply.integral(left, right, native_exception)?)
    };
    let mut index = 0u32;
    while index < bit_count {
        if exponent_bit(exponent, index) {
            result = multiply_reduced(result, factor)?;
        }
        index = index.wrapping_add(1);
        if index < bit_count {
            factor = multiply_reduced(factor, factor)?;
        }
    }
    if negative_modulus && result.as_fixnum() != Some(0) {
        IntegerArithmetic::Subtract.integral(result, modulus, native_exception)
    } else {
        Ok(result)
    }
}

fn integer_power(
    env: *mut c_void, mut base: Value, mut exponent: Value, modulus: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if let Some(modulus) = modulus {
        return modular_power(env, base, exponent, modulus, native_exception);
    }
    if is_integer(exponent) {
        return integral_power(env, base, exponent, native_exception);
    }
    if let Some(exponent) = float_operand(exponent) {
        let Some(base) = integer_float(base) else { unsafe { abort() } };
        return float_power_numbers(base, exponent, native_exception);
    }
    let zero = Value::from_fixnum(0);
    if compare_integers(base, zero) == Ordering::Less
        && rational_parts(exponent).is_some_and(|(_, denominator)| denominator.as_fixnum() != Some(1))
    {
        let complex = box_complex(base, zero, native_exception)?;
        return send_operation(env, complex, c"**", exponent, native_exception);
    }
    if try_coerce_operands(env, &mut base, &mut exponent, false, native_exception)? {
        return send_operation(env, base, c"**", exponent, native_exception);
    }
    integer_coercion_error(env, exponent, native_exception)
}

/// # Safety
///
/// The base must be a live Integer, the environment and operands must remain
/// live through Ruby dispatch, and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_power(
    env: *mut c_void, base: Value, exponent: Value, modulus: Value, has_modulus: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let modulus = has_modulus.then_some(modulus);
    unsafe { write_value_outcome(integer_power(env, base, exponent, modulus, native_exception), payload) }
}

// The order of these tags is part of the rounding-mode ABI.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum DecimalRounding {
    Floor,
    Ceil,
    Truncate,
    HalfUp,
    HalfDown,
    HalfEven,
}

impl DecimalRounding {
    pub(crate) fn nearest(self) -> bool {
        matches!(self, Self::HalfUp | Self::HalfDown | Self::HalfEven)
    }

    pub(crate) fn rounds_toward_zero(self, negative: bool) -> bool {
        match self {
            Self::Floor => !negative,
            Self::Ceil => negative,
            Self::Truncate => true,
            _ => false,
        }
    }

    pub(crate) fn round_quotient(self, numerator: Value, denominator: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let (quotient, remainder, nonzero) = truncated_division(numerator, denominator, true, self.nearest(), native_exception)?;
        if !nonzero {
            return Ok(quotient);
        }

        let zero = Value::from_fixnum(0);
        let negative = compare_integers(numerator, zero) == Ordering::Less;
        if self.rounds_toward_zero(negative) {
            return Ok(quotient);
        }
        let step = if negative { -1 } else { 1 };
        if self.nearest() {
            let magnitude = if negative {
                IntegerArithmetic::Subtract.integral(zero, remainder, native_exception)?
            } else {
                remainder
            };
            let twice = IntegerArithmetic::Add.integral(magnitude, magnitude, native_exception)?;
            let ties_away = matches!(self, Self::HalfUp) || (matches!(self, Self::HalfEven) && exponent_bit(quotient, 0));
            match compare_integers(twice, denominator) {
                Ordering::Less => return Ok(quotient),
                Ordering::Equal if !ties_away => return Ok(quotient),
                _ => {}
            }
        }
        step_integer(quotient, step, native_exception)
    }
}

// For a negative precision the result is an Integer multiple of the scale.
// For a nonnegative precision it is the coefficient of a decimal fraction.
pub(crate) fn round_decimal_fraction(
    env: *mut c_void, numerator: Value, denominator: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let scale = decimal_power(env, u64::from(precision.unsigned_abs()), native_exception)?;
    round_scaled_fraction(numerator, denominator, scale, precision < 0, mode, native_exception)
}

pub(crate) fn round_scaled_fraction(
    numerator: Value, denominator: Value, scale: Value, negative_precision: bool, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let multiply = |left, right| IntegerArithmetic::Multiply.integral(left, right, native_exception);
    if negative_precision {
        let divisor = if denominator.as_fixnum() == Some(1) { scale } else { multiply(denominator, scale)? };
        let quotient = mode.round_quotient(numerator, divisor, native_exception)?;
        return multiply(quotient, scale);
    }
    mode.round_quotient(multiply(numerator, scale)?, denominator, native_exception)
}

fn integer_rounding(
    env: *mut c_void, number: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if precision >= 0 || number.as_fixnum() == Some(0) {
        return Ok(number);
    }

    let zero = Value::from_fixnum(0);
    let negative = compare_integers(number, zero) == Ordering::Less;
    // 2^(3 * digits - 1) is smaller than half of 10^digits. If the
    // magnitude fits in fewer than 3 * digits bits, rounding can be zero
    // without constructing a potentially enormous decimal scale.
    let digits = u64::from(precision.unsigned_abs());
    if (mode.nearest() || mode.rounds_toward_zero(negative)) && u64::from(magnitude_bits(number)) < digits.wrapping_mul(3) {
        return Ok(zero);
    }
    round_decimal_fraction(env, number, Value::from_fixnum(1), precision, mode, native_exception)
}

/// # Safety
///
/// The receiver must be a live Integer, the mode must be valid, and the
/// environment and both writable outcome slots must remain live.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_rounding(
    env: *mut c_void, number: Value, precision: c_int, mode: DecimalRounding, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_rounding(env, number, precision, mode, native_exception), payload) }
}

extern "C" {
    fn malloc(length: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
}

struct IntegerScratch(*mut u8);

impl Drop for IntegerScratch {
    fn drop(&mut self) {
        unsafe { free(self.0.cast()) };
    }
}

struct IntegerDigits {
    bytes: *mut u8,
    start: usize,
}

impl IntegerDigits {
    // The caller reserves one byte per magnitude bit plus room for a sign.
    fn push(&mut self, byte: u8) {
        self.start = self.start.wrapping_sub(1);
        unsafe { self.bytes.add(self.start).write(byte) };
    }

    fn digit(&mut self, digit: u8) {
        self.push(if digit < 10 { b'0'.wrapping_add(digit) } else { b'a'.wrapping_add(digit.wrapping_sub(10)) });
    }

    fn chunk(&mut self, mut value: u64, radix: u64, mut minimum_digits: usize) {
        loop {
            let Some(digit) = value.checked_rem(radix) else { unsafe { abort() } };
            let Some(quotient) = value.checked_div(radix) else { unsafe { abort() } };
            self.digit(digit as u8);
            minimum_digits = minimum_digits.saturating_sub(1);
            if quotient == 0 && minimum_digits == 0 {
                break;
            }
            value = quotient;
        }
    }
}

// Group bits directly for binary, octal, hexadecimal and the other
// power-of-two radices. Only the high limb contributes fewer than 32 bits.
fn render_bit_groups(output: &mut IntegerDigits, words: *const u32, count: usize, radix: u32) {
    let digit_bits = radix.trailing_zeros();
    let digit_mask = u64::from(radix.wrapping_sub(1));
    let mut pending = 0u64;
    let mut pending_bits = 0u32;
    let mut index = 0usize;
    while index < count {
        let word = unsafe { words.add(index).read() };
        index = index.wrapping_add(1);
        let Some(scale) = BINARY_SCALES.get(pending_bits as usize) else { unsafe { abort() } };
        pending |= u64::from(word).wrapping_mul(*scale);
        let word_bits = if index == count { 32u32.wrapping_sub(word.leading_zeros()) } else { 32 };
        pending_bits = pending_bits.wrapping_add(word_bits);
        while pending_bits >= digit_bits {
            output.digit((pending & digit_mask) as u8);
            let Some(rest) = pending.checked_div(u64::from(radix)) else { unsafe { abort() } };
            pending = rest;
            pending_bits = pending_bits.wrapping_sub(digit_bits);
        }
    }
    if pending_bits != 0 {
        output.digit(pending as u8);
    }
}

fn render_radix_chunks(output: &mut IntegerDigits, scratch: *mut u32, mut count: usize, radix: u32) {
    // Divide by the largest power of the radix that fits in one limb.
    // Lower chunks must keep their leading zeros.
    let mut factor = radix;
    let mut digits = 1usize;
    while let Some(next) = factor.checked_mul(radix) {
        factor = next;
        digits = digits.wrapping_add(1);
    }
    let divisor = u64::from(factor);
    while count != 0 {
        let mut remainder = 0u64;
        let mut index = count;
        while index != 0 {
            index = index.wrapping_sub(1);
            let word = unsafe { scratch.add(index) };
            let dividend = (remainder << 32) | u64::from(unsafe { word.read() });
            let Some(quotient) = dividend.checked_div(divisor) else { unsafe { abort() } };
            let Some(rest) = dividend.checked_rem(divisor) else { unsafe { abort() } };
            unsafe { word.write(quotient as u32) };
            remainder = rest;
        }
        while count != 0 && unsafe { scratch.add(count.wrapping_sub(1)).read() } == 0 {
            count = count.wrapping_sub(1);
        }
        output.chunk(remainder, u64::from(radix), if count == 0 { 0 } else { digits });
    }
}

pub(crate) fn with_integer_text<T>(
    env: *mut c_void, number: Value, radix: u32, native_exception: *mut c_void,
    finish: impl FnOnce(*const u8, usize) -> RubyResult<T>,
) -> RubyResult<T> {
    if let Some(number) = number.as_fixnum() {
        let mut bytes = [0u8; 64];
        let mut digits = IntegerDigits { bytes: bytes.as_mut_ptr(), start: bytes.len() };
        digits.chunk(number.unsigned_abs(), u64::from(radix), 0);
        if number < 0 {
            digits.push(b'-');
        }
        return finish(unsafe { bytes.as_ptr().add(digits.start) }, bytes.len().wrapping_sub(digits.start));
    }

    let mut count = 0;
    let mut negative = false;
    let words = unsafe { crate::bignum::nat_rust_bignum_words(number, &mut count, &mut negative) };
    if count == 0 {
        return finish(c"0".as_ptr().cast(), 1);
    }

    // The native limb pointer is borrowed only until formatting finishes.
    // The allocation and conversion below do not invoke the Ruby collector.
    let bit_groups = radix.is_power_of_two();
    let bits_per_digit = 31u32.wrapping_sub(radix.leading_zeros()) as usize;
    let Some(text_capacity) = count.checked_mul(32)
        .and_then(|bits| bits.checked_div(bits_per_digit))
        .and_then(|digits| digits.checked_add(2)) // Round up and leave room for the sign.
    else {
        return integer_error(env, c"NoMemoryError", c"Integer string is too large", native_exception);
    };
    let scratch_bytes = if bit_groups { 0 } else { count.wrapping_mul(size_of::<u32>()) };
    let Some(capacity) = text_capacity.checked_add(scratch_bytes) else {
        return integer_error(env, c"NoMemoryError", c"Integer string is too large", native_exception);
    };
    let allocation = IntegerScratch(unsafe { malloc(capacity) }.cast());
    if allocation.0.is_null() {
        return integer_error(env, c"NoMemoryError", c"unable to allocate Integer string", native_exception);
    }
    let bytes = unsafe { allocation.0.add(scratch_bytes) };
    let mut digits = IntegerDigits { bytes, start: text_capacity };
    if bit_groups {
        render_bit_groups(&mut digits, words, count, radix);
    } else {
        let scratch = allocation.0.cast::<u32>();
        unsafe { memcpy(scratch.cast(), words.cast(), scratch_bytes) };
        render_radix_chunks(&mut digits, scratch, count, radix);
    }
    if negative {
        digits.push(b'-');
    }
    finish(unsafe { bytes.add(digits.start) }, text_capacity.wrapping_sub(digits.start))
}

fn format_integer(env: *mut c_void, number: Value, radix: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    if !(2..=36).contains(&radix) {
        let mut detail = 0;
        let status = unsafe { invalid_integer_radix(env, radix, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }

    with_integer_text(env, number, radix as u32, native_exception, |bytes, length| {
        let mut detail = 0;
        let status = unsafe { nat_rust_integer_text_string(bytes, length, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    })
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and both outcome
/// slots must be valid through construction of the Ruby String.
#[no_mangle]
unsafe extern "C" fn nat_rust_format_integer(
    env: *mut c_void, number: Value, radix: c_int, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(format_integer(env, number, radix, native_exception), payload) }
}

pub(crate) fn integer_float(number: Value) -> Option<f64> {
    if let Some(number) = number.as_fixnum() {
        return Some(number as f64);
    }
    if !unsafe { crate::object::is_integer(number) } {
        return None;
    }

    let mut count = 0;
    let mut negative = false;
    let words = unsafe { crate::bignum::nat_rust_bignum_words(number, &mut count, &mut negative) };
    Some(unsafe { nat_rust_integer_words_to_double(words, count, negative) })
}

fn binary_scale(bits: usize) -> u64 {
    BINARY_SCALES.get(bits).copied().unwrap_or_else(|| unsafe { abort() })
}

/// # Safety
///
/// The words must point to a live, normalized magnitude with the least
/// significant word first. A zero-length magnitude may use a null pointer.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_words_to_double(words: *const u32, count: usize, negative: bool) -> f64 {
    if count == 0 {
        return 0.0;
    }
    let sign = if negative { 1u64 << 63 } else { 0 };
    // At least 1025 magnitude bits, which is past the binary64 overflow midpoint.
    if count > 32 {
        return f64::from_bits(sign | f64::INFINITY.to_bits());
    }

    let high = unsafe { words.add(count.wrapping_sub(1)).read() };
    let width = count.wrapping_mul(32).wrapping_sub(high.leading_zeros() as usize);
    if width <= 53 {
        let low = u64::from(unsafe { words.read() });
        let magnitude = if count == 2 { (u64::from(high) << 32) | low } else { low };
        return f64::from_bits(sign | (magnitude as f64).to_bits());
    }

    // Extract the 53 significant bits and the first discarded bit.
    let cut = width.wrapping_sub(54);
    let index = cut / 32;
    let offset = cut % 32;
    let low = u64::from(unsafe { words.add(index).read() });
    let middle = u64::from(unsafe { words.add(index.wrapping_add(1)).read() });
    let scale = binary_scale(offset);
    let Some(mut prefix) = ((middle << 32) | low).checked_div(scale) else { unsafe { abort() } };
    let next = index.wrapping_add(2);
    if next < count {
        // A third word is needed only when the offset leaves less than
        // 54 bits in the two lower words.
        let upper = u64::from(unsafe { words.add(next).read() });
        prefix |= upper.wrapping_mul(binary_scale(64usize.wrapping_sub(offset)));
    }
    let mut significand = prefix >> 1;
    if prefix & 1 != 0 {
        // At the midpoint, round to an even significand; any nonzero
        // bit below the first discarded bit makes the value above it.
        let mut sticky = low & scale.wrapping_sub(1) != 0;
        let mut lower = 0usize;
        while !sticky && lower < index {
            sticky = unsafe { words.add(lower).read() } != 0;
            lower = lower.wrapping_add(1);
        }
        if sticky || significand & 1 != 0 {
            significand = significand.wrapping_add(1);
        }
    }

    let exponent = (width as u64).wrapping_add(1022) << 52;
    let fraction = significand.wrapping_sub(1u64 << 52);
    // Adding the fraction carries into the exponent after rounding,
    // including the transition from Float::MAX to infinity.
    f64::from_bits(sign | exponent.wrapping_add(fraction))
}

/// # Safety
///
/// The receiver must be a live Integer, and both outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_to_float(
    number: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let Some(number) = integer_float(number) else { unsafe { abort() } };
    unsafe { write_value_outcome(box_float(number, native_exception), payload) }
}

fn integer_bit_at(number: Value, offset: Value) -> Value {
    let zero = Value::from_fixnum(0);
    if compare_integers(offset, zero) == Ordering::Less {
        return zero;
    }
    let Some(offset) = offset.as_fixnum().map(|value| value as usize) else {
        return Value::from_fixnum(i64::from(compare_integers(number, zero) == Ordering::Less));
    };
    let bit = if let Some(number) = number.as_fixnum() {
        match BINARY_SCALES.get(offset) {
            Some(mask) => (number as u64 & *mask) != 0,
            None => number < 0,
        }
    } else {
        let mut count = 0;
        let mut negative = false;
        let words = unsafe { crate::bignum::nat_rust_bignum_words(number, &mut count, &mut negative) };
        let index = offset / 32;
        if index >= count {
            negative
        } else {
            let mut word = unsafe { words.add(index).read() };
            if negative {
                // Two's complement is the complement of magnitude minus one.
                // The subtraction borrows through all the lower zero limbs.
                let mut lower = 0usize;
                while lower < index && unsafe { words.add(lower).read() } == 0 {
                    lower = lower.wrapping_add(1);
                }
                word = !word.wrapping_sub(u32::from(lower == index));
            }
            let mask = binary_scale(offset % 32);
            u64::from(word) & mask != 0
        }
    };
    Value::from_fixnum(i64::from(bit))
}

fn low_bits(
    env: *mut c_void, number: Value, length: i64, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    if length == 0 {
        return Ok(zero);
    }
    if compare_integers(number, zero) != Ordering::Less && u64::from(magnitude_bits(number)) <= length as u64 {
        return Ok(number);
    }
    let mask = if let Some(scale) = BINARY_SCALES.get(length as usize) {
        Value::from_fixnum(scale.wrapping_sub(1) as i64)
    } else {
        let one = Value::from_fixnum(1);
        let high = integer_shift(env, one, Value::from_fixnum(length), true, native_exception)?;
        IntegerArithmetic::Subtract.integral(high, one, native_exception)?
    };
    IntegerBits::And.binary(env, number, mask, native_exception)
}

fn integer_slice(
    env: *mut c_void, number: Value, offset: Value, length: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let Some(length) = length else {
        return integer_shift(env, number, offset, false, native_exception);
    };
    // MRI's two-argument bignum path converts both operands to signed
    // long long before processing the slice, even for a negative length.
    if number.as_fixnum().is_none() && [offset, length].iter().any(|value| {
        value.as_fixnum().is_none() && IntegerBits::Length.width(*value).as_fixnum().is_some_and(|width| width > 63)
    }) {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'long long'", native_exception);
    }
    if compare_integers(length, zero) == Ordering::Less {
        return integer_shift(env, number, offset, false, native_exception);
    }
    let Some(length) = length.as_fixnum() else {
        return shift_width_error(env, native_exception);
    };
    if length == 0 {
        return Ok(zero);
    }
    if compare_integers(offset, zero) == Ordering::Less {
        let Some(offset_fixnum) = offset.as_fixnum() else {
            return if number.as_fixnum() == Some(0) { Ok(zero) } else { shift_width_error(env, native_exception) };
        };
        let remaining = length.wrapping_add(offset_fixnum);
        if remaining <= 0 {
            return Ok(zero);
        }
        let truncated = low_bits(env, number, remaining, native_exception)?;
        return integer_shift(env, truncated, offset, false, native_exception);
    }
    let shifted = integer_shift(env, number, offset, false, native_exception)?;
    low_bits(env, shifted, length, native_exception)
}

fn beginless_slice(
    env: *mut c_void, number: Value, length: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some(mut length) = length.as_fixnum().map(|length| length as u64) else {
        return shift_width_error(env, native_exception);
    };
    let zero = Value::from_fixnum(0);
    if length == 0 || number.as_fixnum() == Some(0) {
        return Ok(zero);
    }
    if let Some(number) = number.as_fixnum() {
        if length <= u64::from(number.trailing_zeros()) {
            return Ok(zero);
        }
    } else {
        // An integer's sign does not change the number of low zero bits.
        let mut count = 0;
        let mut negative = false;
        let words = unsafe { crate::bignum::nat_rust_bignum_words(number, &mut count, &mut negative) };
        let mut index = 0usize;
        while index < count {
            let word = unsafe { words.add(index).read() };
            if length <= u64::from(word.trailing_zeros()) {
                return Ok(zero);
            }
            if word != 0 {
                break;
            }
            length = length.wrapping_sub(32);
            index = index.wrapping_add(1);
        }
    }
    integer_error(env, c"ArgumentError", c"The beginless range for Integer#[] results in infinity", native_exception)
}

fn integer_range_slice(
    env: *mut c_void, number: Value, begin: Value, end: Value, exclusive: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let zero = Value::from_fixnum(0);
    let one = Value::from_fixnum(1);
    if begin.is_nil() && end.is_nil() {
        return integer_error(env, c"ArgumentError", c"comparison of NilClass with 0 failed", native_exception);
    }
    let start = if begin.is_nil() { zero } else { begin };
    let offset = integer_index(env, start, native_exception)?;
    if end.is_nil() {
        return integer_slice(env, number, offset, None, native_exception);
    }
    let length = if begin.is_nil() {
        end
    } else if is_integer(end) && is_integer(start) {
        IntegerArithmetic::Subtract.integral(end, start, native_exception)?
    } else {
        send_operation(env, end, c"-", start, native_exception)?
    };
    let negative = if is_integer(length) {
        compare_integers(length, zero) == Ordering::Less
    } else {
        send_operation(env, length, c"<", zero, native_exception)?.is_truthy()
    };
    if negative {
        return if begin.is_nil() { Ok(zero) } else { integer_slice(env, number, offset, None, native_exception) };
    }
    let length = if exclusive {
        length
    } else if is_integer(length) {
        step_integer(length, 1, native_exception)?
    } else {
        send_operation(env, length, c"+", one, native_exception)?
    };
    let length = integer_index(env, length, native_exception)?;
    if begin.is_nil() {
        return beginless_slice(env, number, length, native_exception);
    }
    match length.as_fixnum() {
        Some(0) => Ok(zero),
        Some(1) => Ok(integer_bit_at(number, offset)),
        _ => integer_slice(env, number, offset, Some(length), native_exception),
    }
}

fn integer_ref(
    env: *mut c_void, number: Value, offset: Value, length: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if length.is_none() {
        if let Some((begin, end, exclusive)) = range_endpoints(offset) {
            return integer_range_slice(env, number, begin, end, exclusive, native_exception);
        }
    }
    let offset = integer_index(env, offset, native_exception)?;
    let Some(length) = length else {
        return Ok(integer_bit_at(number, offset));
    };
    let length = integer_index(env, length, native_exception)?;
    integer_slice(env, number, offset, Some(length), native_exception)
}

/// # Safety
///
/// The receiver must be a live Integer. Arguments and the environment must
/// remain live through Ruby dispatch, with valid writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_ref(
    env: *mut c_void, number: Value, offset: Value, length: Value, has_length: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = integer_ref(env, number, offset, has_length.then_some(length), native_exception);
    unsafe { write_value_outcome(result, payload) }
}

// Keep the ABI tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum IntegerGcdOperation {
    Gcd,
    Lcm,
    GcdLcm,
}

pub(crate) fn greatest_common_divisor(mut left: Value, mut right: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if left.as_fixnum() == Some(0) {
        return integer_absolute(right, native_exception);
    }
    // Signed remainders are sufficient for Euclid's algorithm. This
    // avoids copying negative bignum inputs just to clear their sign.
    while right.as_fixnum() != Some(0) {
        let (_, remainder, _) = truncated_division(left, right, false, true, native_exception)?;
        left = right;
        right = remainder;
    }
    integer_absolute(left, native_exception)
}

fn least_common_multiple(
    left: Value, right: Value, gcd: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if left.as_fixnum() == Some(0) || right.as_fixnum() == Some(0) {
        return Ok(Value::from_fixnum(0));
    }
    // Divide before multiplying to keep the intermediate values smaller.
    let (factor, _, _) = truncated_division(left, gcd, true, false, native_exception)?;
    integer_absolute(IntegerArithmetic::Multiply.integral(factor, right, native_exception)?, native_exception)
}

fn integer_gcd_operation(
    env: *mut c_void, left: Value, right: Value, operation: IntegerGcdOperation, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if !is_integer(right) {
        return integer_error(env, c"TypeError", c"not an integer", native_exception);
    }
    let gcd = greatest_common_divisor(left, right, native_exception)?;
    match operation {
        IntegerGcdOperation::Gcd => Ok(gcd),
        IntegerGcdOperation::Lcm => least_common_multiple(left, right, gcd, native_exception),
        IntegerGcdOperation::GcdLcm => array_pair(gcd, least_common_multiple(left, right, gcd, native_exception)?, native_exception),
    }
}

/// # Safety
///
/// The receiver must be a live Integer, the operation must be valid, and
/// the caller must keep the operands, environment, and outcome slots live.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_gcd(
    env: *mut c_void, left: Value, right: Value, operation: IntegerGcdOperation,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_gcd_operation(env, left, right, operation, native_exception), payload) }
}

extern "C" {
}

fn fixnum_sqrt(number: u64) -> u64 {
    if number <= 1 {
        return number;
    }

    let width = 64u32.wrapping_sub(number.leading_zeros());
    let mut estimate = binary_scale((width.wrapping_add(1) / 2) as usize);
    loop {
        let Some(quotient) = number.checked_div(estimate) else { unsafe { abort() } };
        let next = estimate.wrapping_add(quotient) >> 1;
        if next >= estimate {
            return estimate;
        }
        estimate = next;
    }
}

fn integer_sqrt(env: *mut c_void, argument: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let number = integer_index(env, argument, native_exception)?;
    if compare_integers(number, Value::from_fixnum(0)) == Ordering::Less {
        let mut detail = 0;
        let status = unsafe { integer_sqrt_domain_error(env, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }
    if let Some(number) = number.as_fixnum() {
        return Ok(Value::from_fixnum(fixnum_sqrt(number as u64) as i64));
    }

    // Start above the root. Each integer Newton step decreases the
    // estimate until the next step would stay put or increase it.
    let one = Value::from_fixnum(1);
    let shift = Value::from_fixnum(i64::from(magnitude_bits(number).wrapping_add(1) / 2));
    let mut estimate = integer_shift(env, one, shift, true, native_exception)?;
    loop {
        let (quotient, _, _) = truncated_division(number, estimate, true, false, native_exception)?;
        let sum = IntegerArithmetic::Add.integral(estimate, quotient, native_exception)?;
        let next = integer_shift(env, sum, one, false, native_exception)?;
        if compare_integers(next, estimate) != Ordering::Less {
            return Ok(estimate);
        }
        estimate = next;
    }
}

/// # Safety
///
/// The environment and argument must remain live through Ruby conversion.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_sqrt(
    env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_sqrt(env, argument, native_exception), payload) }
}

// Keep these tags in sync with integer_methods.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum CharacterEncoding {
    Ascii,
    Binary,
    Utf8,
    Other,
}

extern "C" {
    fn nat_rust_default_internal_encoding() -> *mut c_void;
}

fn chr_error<T>(
    env: *mut c_void, codepoint: i64, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<T> {
    let mut detail = 0;
    let status = unsafe { nat_rust_chr_error(env, codepoint, encoding, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    unsafe { abort() }
}

fn integer_codepoint(env: *mut c_void, number: Value, native_exception: *mut c_void) -> RubyResult<u32> {
    let Some(number) = number.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum out of char range", native_exception);
    };
    match u32::try_from(number) {
        Ok(codepoint) => Ok(codepoint),
        Err(_) => chr_error(env, number, null_mut(), native_exception),
    }
}

fn chr_from_bytes(
    bytes: *const u8, length: usize, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_chr_from_bytes(bytes, length, encoding, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn chr_in_encoding(
    env: *mut c_void, codepoint: u32, encoding: *mut c_void, kind: CharacterEncoding, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let in_range = match kind {
        CharacterEncoding::Ascii | CharacterEncoding::Binary => codepoint <= 0xff,
        CharacterEncoding::Utf8 => codepoint <= 0x10ffff,
        CharacterEncoding::Other => unsafe { nat_rust_chr_codepoint_in_range(encoding, codepoint) },
    };
    if !in_range {
        return chr_error(env, i64::from(codepoint), null_mut(), native_exception);
    }

    match kind {
        CharacterEncoding::Ascii if codepoint > 0x7f => chr_error(env, i64::from(codepoint), encoding, native_exception),
        CharacterEncoding::Ascii | CharacterEncoding::Binary => {
            let byte = codepoint as u8;
            chr_from_bytes(&byte, 1, encoding, native_exception)
        }
        CharacterEncoding::Utf8 => {
            let Some(character) = char::from_u32(codepoint) else {
                return chr_error(env, i64::from(codepoint), encoding, native_exception);
            };
            let mut bytes = [0u8; 4];
            let length = unsafe { write_utf8_character(character, bytes.as_mut_ptr()) };
            chr_from_bytes(bytes.as_ptr(), length, encoding, native_exception)
        }
        CharacterEncoding::Other => {
            if !unsafe { nat_rust_chr_valid_codepoint(encoding, codepoint) } {
                return chr_error(env, i64::from(codepoint), encoding, native_exception);
            }
            let mut detail = 0;
            let status = unsafe { nat_rust_encode_chr(encoding, codepoint, native_exception, &mut detail) };
            read_value_outcome(status, detail)
        }
    }
}

pub(crate) fn chr_for_concat(
    env: *mut c_void, number: Value, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let codepoint = integer_codepoint(env, number, native_exception)?;
    let kind = unsafe { nat_rust_chr_encoding_kind(encoding) };
    if matches!(kind, CharacterEncoding::Ascii) && (0x80..=0xff).contains(&codepoint) {
        return chr_in_encoding(env, codepoint, unsafe { nat_rust_binary_encoding() }, CharacterEncoding::Binary, native_exception);
    }
    chr_in_encoding(env, codepoint, encoding, kind, native_exception)
}

/// # Safety
///
/// The receiver must be a live Integer. The environment, optional encoding,
/// and both writable outcome slots must remain live through coercion.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_chr(
    env: *mut c_void, number: Value, encoding: Value, has_encoding: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let codepoint = integer_codepoint(env, number, native_exception)?;
        let (encoding, kind) = if has_encoding {
            let encoding = resolve_string_encoding(env, encoding, native_exception)?;
            (encoding, unsafe { nat_rust_chr_encoding_kind(encoding) })
        } else if codepoint <= 0x7f {
            (unsafe { nat_rust_ascii_encoding() }, CharacterEncoding::Ascii)
        } else if codepoint <= 0xff {
            (unsafe { nat_rust_binary_encoding() }, CharacterEncoding::Binary)
        } else {
            let encoding = unsafe { nat_rust_default_internal_encoding() };
            if encoding.is_null() {
                return chr_error(env, i64::from(codepoint), null_mut(), native_exception);
            }
            (encoding, unsafe { nat_rust_chr_encoding_kind(encoding) })
        };
        chr_in_encoding(env, codepoint, encoding, kind, native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}

fn scale_ratio(
    env: *mut c_void, numerator: Value, denominator: Value, exponent: i64, native_exception: *mut c_void,
) -> RubyResult<(Value, Value)> {
    if exponent >= 0 {
        let numerator = integer_shift(env, numerator, Value::from_fixnum(exponent), true, native_exception)?;
        return Ok((numerator, denominator));
    }
    let denominator = integer_shift(env, denominator, Value::from_fixnum(exponent.wrapping_neg()), true, native_exception)?;
    Ok((numerator, denominator))
}

// Convert numerator / denominator * 2^scale with just one rounding step.
// Both arguments are integers and the denominator is nonzero.
pub(crate) fn integer_ratio_to_float(
    env: *mut c_void, numerator: Value, denominator: Value, scale: i64, native_exception: *mut c_void,
) -> RubyResult<f64> {
    const LEADING_BIT: u64 = 1 << 52;
    const EXACT_INTEGER_LIMIT: u64 = 1 << 53;
    if scale == 0 {
        if let (Some(numerator), Some(denominator)) = (numerator.as_fixnum(), denominator.as_fixnum()) {
            if numerator.unsigned_abs() <= EXACT_INTEGER_LIMIT && denominator.unsigned_abs() <= EXACT_INTEGER_LIMIT {
                return Ok(numerator as f64 / denominator as f64);
            }
        }
    }

    let zero = Value::from_fixnum(0);
    let negative = (compare_integers(numerator, zero) == Ordering::Less)
        != (compare_integers(denominator, zero) == Ordering::Less);
    let sign = if negative { 1u64 << 63 } else { 0 };
    if numerator.as_fixnum() == Some(0) {
        return Ok(f64::from_bits(sign));
    }

    let delta = i64::from(magnitude_bits(numerator)).wrapping_sub(i64::from(magnitude_bits(denominator)));
    let estimate = delta.wrapping_add(scale);
    if estimate > 1024 {
        return Ok(f64::from_bits(sign | f64::INFINITY.to_bits()));
    }
    if estimate < -1075 {
        return Ok(f64::from_bits(sign));
    }

    let numerator = integer_absolute(numerator, native_exception)?;
    let denominator = integer_absolute(denominator, native_exception)?;
    // The true exponent is either the bit-width difference or one less.
    let (normalized_numerator, normalized_denominator) =
        scale_ratio(env, numerator, denominator, delta.wrapping_neg(), native_exception)?;
    let below = compare_integers(normalized_numerator, normalized_denominator) == Ordering::Less;
    let exponent = estimate.wrapping_sub(i64::from(below));
    if exponent >= 1024 {
        return Ok(f64::from_bits(sign | f64::INFINITY.to_bits()));
    }

    // Subnormals use the same fixed quantum, 2^-1074, down to zero.
    let quantum = exponent.max(-1022).wrapping_sub(52);
    let (numerator, denominator) =
        scale_ratio(env, numerator, denominator, scale.wrapping_sub(quantum), native_exception)?;
    let (quotient, remainder, inexact) = truncated_division(numerator, denominator, true, true, native_exception)?;
    let Some(significand) = quotient.as_fixnum() else { unsafe { abort() } };
    let mut significand = significand as u64;
    if inexact {
        let midpoint = IntegerArithmetic::Add.integral(remainder, remainder, native_exception)?;
        let order = compare_integers(midpoint, denominator);
        if order == Ordering::Greater || (order == Ordering::Equal && significand & 1 != 0) {
            significand = significand.wrapping_add(1);
        }
    }
    let bits = if exponent < -1022 {
        significand
    } else {
        let biased_exponent = (exponent.wrapping_add(1023) as u64) << 52;
        // The rounded significand can carry into the next exponent.
        biased_exponent.wrapping_add(significand.wrapping_sub(LEADING_BIT))
    };
    Ok(f64::from_bits(sign | bits))
}

fn integer_fdiv(
    env: *mut c_void, mut left: Value, mut right: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if is_integer(right) && right.as_fixnum() != Some(0) {
        return box_float(integer_ratio_to_float(env, left, right, 0, native_exception)?, native_exception);
    }
    let divisor = if right.as_fixnum() == Some(0) { Some(0.0) } else { float_operand(right) };
    if let Some(divisor) = divisor {
        let Some(dividend) = integer_float(left) else { unsafe { abort() } };
        if dividend.is_finite() || divisor.is_nan() {
            return box_float(dividend / divisor, native_exception);
        }
        // MRI only uses exact scaled division for a Float divisor when
        // conversion of the Integer dividend overflowed.
        if divisor == 0.0 {
            return zero_division(env, native_exception);
        }
        let Some(fraction) = BinaryFraction::from_float(divisor) else {
            return float_domain_error(env, divisor, native_exception);
        };
        let result = integer_ratio_to_float(
            env, left, Value::from_fixnum(fraction.significand), i64::from(fraction.exponent).wrapping_neg(), native_exception,
        )?;
        return box_float(result, native_exception);
    }

    if !try_coerce_operands(env, &mut left, &mut right, false, native_exception)? {
        return integer_coercion_error(env, right, native_exception);
    }
    let result = send_operation(env, left, c"fdiv", right, native_exception)?;
    if float_operand(result).is_some() {
        return Ok(result);
    }
    if result.is_nil() {
        return integer_error(env, c"TypeError", c"no implicit conversion to float from nil", native_exception);
    }
    if unsafe { crate::object::is_string(result) } {
        return integer_error(env, c"TypeError", c"no implicit conversion to float from string", native_exception);
    }
    let result = match integer_float(result) {
        Some(number) => number,
        None => numeric_double(env, result, native_exception)?,
    };
    box_float(result, native_exception)
}

/// # Safety
///
/// The receiver must be a live Integer. The environment and operand must
/// remain live through coercion, and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_integer_fdiv(
    env: *mut c_void, left: Value, right: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(integer_fdiv(env, left, right, native_exception), payload) }
}

extern "C" {
}

fn integer_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn first(args: &crate::rust_method::MethodArgs) -> Value {
    if args.len() > 0 { args.get(0) } else { Value::NIL }
}

fn arithmetic_method(env: *mut c_void, number: Value, other: Value, operation: IntegerArithmetic, ne: *mut c_void) -> RubyResult<Value> {
    integer_outcome(|payload| unsafe { nat_rust_integer_arithmetic(env, number, other, operation, ne, payload) })
}

fn compare_method(env: *mut c_void, number: Value, other: Value, comparison: NumericComparison, ne: *mut c_void) -> RubyResult<Value> {
    integer_outcome(|payload| unsafe { nat_rust_compare_integer(env, number, other, comparison, ne, payload) })
}

fn bits_method(env: *mut c_void, number: Value, operand: Value, operation: IntegerBits, ne: *mut c_void) -> RubyResult<Value> {
    integer_outcome(|payload| unsafe { nat_rust_integer_bits(env, number, operand, operation, ne, payload) })
}

fn gcd_method(env: *mut c_void, number: Value, other: Value, operation: IntegerGcdOperation, ne: *mut c_void) -> RubyResult<Value> {
    integer_outcome(|payload| unsafe { nat_rust_integer_gcd(env, number, other, operation, ne, payload) })
}

fn iterate_method(env: *mut c_void, number: Value, limit: Value, mode: IntegerIteration, block: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    integer_outcome(|payload| unsafe { nat_rust_iterate_integer(env, number, limit, mode, block, ne, payload) })
}

fn rounding_precision(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<c_int> {
    let mut detail = 0;
    let status = unsafe { nat_rust_rounding_precision(env, value, ne, &mut detail) };
    Ok(read_outcome(status, detail)? as i64 as c_int)
}

fn directed_rounding(env: *mut c_void, number: Value, args: &crate::rust_method::MethodArgs, mode: DecimalRounding, ne: *mut c_void) -> RubyResult<Value> {
    let precision = if args.len() > 0 { rounding_precision(env, args.get(0), ne)? } else { 0 };
    integer_outcome(|payload| unsafe { nat_rust_integer_rounding(env, number, precision, mode, ne, payload) })
}

macro_rules! integer_binary {
    ($export:ident, $helper:ident, $operation:expr) => {
        crate::rust_method::rust_method!($export, |env, number, args, _, _, ne| $helper(env, number, args.get(0), $operation, ne));
    };
}

macro_rules! integer_unary {
    ($export:ident, $helper:ident, $operation:expr) => {
        crate::rust_method::rust_method!($export, |env, number, _, _, _, ne| $helper(env, number, Value::NIL, $operation, ne));
    };
}

integer_binary!(nat_rust_integer_add, arithmetic_method, IntegerArithmetic::Add);
integer_binary!(nat_rust_integer_sub, arithmetic_method, IntegerArithmetic::Subtract);
integer_binary!(nat_rust_integer_mul, arithmetic_method, IntegerArithmetic::Multiply);
integer_binary!(nat_rust_integer_div, arithmetic_method, IntegerArithmetic::Divide);
integer_binary!(nat_rust_integer_mod, arithmetic_method, IntegerArithmetic::Modulo);
integer_binary!(nat_rust_integer_divmod, arithmetic_method, IntegerArithmetic::Divmod);
integer_unary!(nat_rust_integer_negate, arithmetic_method, IntegerArithmetic::Negate);
integer_unary!(nat_rust_integer_abs, arithmetic_method, IntegerArithmetic::Absolute);
integer_unary!(nat_rust_integer_succ, arithmetic_method, IntegerArithmetic::Successor);
integer_unary!(nat_rust_integer_pred, arithmetic_method, IntegerArithmetic::Predecessor);
integer_binary!(nat_rust_integer_cmp, compare_method, NumericComparison::Order);
integer_binary!(nat_rust_integer_eq, compare_method, NumericComparison::Equal);
integer_binary!(nat_rust_integer_lt, compare_method, NumericComparison::Less);
integer_binary!(nat_rust_integer_lte, compare_method, NumericComparison::LessOrEqual);
integer_binary!(nat_rust_integer_gt, compare_method, NumericComparison::Greater);
integer_binary!(nat_rust_integer_gte, compare_method, NumericComparison::GreaterOrEqual);
integer_binary!(nat_rust_integer_and, bits_method, IntegerBits::And);
integer_binary!(nat_rust_integer_or, bits_method, IntegerBits::Or);
integer_binary!(nat_rust_integer_xor, bits_method, IntegerBits::Xor);
integer_unary!(nat_rust_integer_complement, bits_method, IntegerBits::Complement);
integer_binary!(nat_rust_integer_left_shift, bits_method, IntegerBits::Left);
integer_binary!(nat_rust_integer_right_shift, bits_method, IntegerBits::Right);
integer_unary!(nat_rust_integer_bit_length, bits_method, IntegerBits::Length);
integer_unary!(nat_rust_integer_size, bits_method, IntegerBits::Size);
integer_binary!(nat_rust_integer_allbits_p, bits_method, IntegerBits::All);
integer_binary!(nat_rust_integer_anybits_p, bits_method, IntegerBits::Any);
integer_binary!(nat_rust_integer_nobits_p, bits_method, IntegerBits::None);
integer_unary!(nat_rust_integer_even_p, bits_method, IntegerBits::Even);
integer_unary!(nat_rust_integer_odd_p, bits_method, IntegerBits::Odd);
integer_unary!(nat_rust_integer_zero_p, bits_method, IntegerBits::Zero);
integer_binary!(nat_rust_integer_gcd_method, gcd_method, IntegerGcdOperation::Gcd);
integer_binary!(nat_rust_integer_lcm, gcd_method, IntegerGcdOperation::Lcm);
integer_binary!(nat_rust_integer_gcdlcm, gcd_method, IntegerGcdOperation::GcdLcm);

crate::rust_method::rust_method!(nat_rust_integer_times, |env, number, _, _, block, ne| iterate_method(env, number, Value::NIL, IntegerIteration::Times, block, ne));
crate::rust_method::rust_method!(nat_rust_integer_upto, |env, number, args, _, block, ne| iterate_method(env, number, args.get(0), IntegerIteration::Upto, block, ne));
crate::rust_method::rust_method!(nat_rust_integer_downto, |env, number, args, _, block, ne| iterate_method(env, number, args.get(0), IntegerIteration::Downto, block, ne));
crate::rust_method::rust_method!(nat_rust_integer_to_s, |env, number, args, _, _, ne| {
    let radix = if args.len() > 0 { rounding_precision(env, args.get(0), ne)? } else { 10 };
    integer_outcome(|payload| unsafe { nat_rust_format_integer(env, number, radix, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_inspect, |env, number, _, _, _, ne| {
    integer_outcome(|payload| unsafe { nat_rust_format_integer(env, number, 10, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_to_f, |_, number, _, _, _, ne| integer_outcome(|payload| unsafe { nat_rust_integer_to_float(number, ne, payload) }));
crate::rust_method::rust_method!(nat_rust_integer_fdiv_method, |env, number, args, _, _, ne| {
    integer_outcome(|payload| unsafe { nat_rust_integer_fdiv(env, number, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_pow, |env, number, args, _, _, ne| {
    integer_outcome(|payload| unsafe { nat_rust_integer_power(env, number, args.get(0), Value::NIL, false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_powmod, |env, number, args, _, _, ne| {
    let has_modulus = args.len() > 1;
    let modulus = if has_modulus { args.get(1) } else { Value::NIL };
    integer_outcome(|payload| unsafe { nat_rust_integer_power(env, number, args.get(0), modulus, has_modulus, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_floor, |env, number, args, _, _, ne| directed_rounding(env, number, &args, DecimalRounding::Floor, ne));
crate::rust_method::rust_method!(nat_rust_integer_ceil, |env, number, args, _, _, ne| directed_rounding(env, number, &args, DecimalRounding::Ceil, ne));
crate::rust_method::rust_method!(nat_rust_integer_truncate, |env, number, args, _, _, ne| directed_rounding(env, number, &args, DecimalRounding::Truncate, ne));
crate::rust_method::rust_method!(nat_rust_integer_round, |env, number, args, keywords, _, ne| {
    if args.len() == 0 {
        return Ok(number);
    }
    let precision = rounding_precision(env, args.get(0), ne)?;
    let half = keywords.get(0).unwrap_or(Value::NIL);
    let mut detail = 0;
    let status = unsafe { nat_rust_rounding_mode(env, half, ne, &mut detail) };
    let mode = match read_outcome(status, detail)? {
        4 => DecimalRounding::HalfDown,
        5 => DecimalRounding::HalfEven,
        _ => DecimalRounding::HalfUp,
    };
    integer_outcome(|payload| unsafe { nat_rust_integer_rounding(env, number, precision, mode, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_chr_method, |env, number, args, _, _, ne| {
    let has_encoding = args.len() > 0;
    integer_outcome(|payload| unsafe { nat_rust_integer_chr(env, number, first(&args), has_encoding, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_sqrt_method, |env, _, args, _, _, ne| {
    integer_outcome(|payload| unsafe { nat_rust_integer_sqrt(env, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_ref_method, |env, number, args, _, _, ne| {
    let has_length = args.len() > 1;
    let length = if has_length { args.get(1) } else { Value::NIL };
    integer_outcome(|payload| unsafe { nat_rust_integer_ref(env, number, args.get(0), length, has_length, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_integer_self, |_, number, _, _, _, _| Ok(number));
crate::rust_method::rust_method!(nat_rust_integer_denominator, |_, _, _, _, _, _| Ok(Value::from_fixnum(1)));

crate::rust_method::rust_method!(nat_rust_integer_neq, |env, integer, args, _, _, ne| {
    let equal = crate::send_with_arguments(env, integer, c"==", &[args.get(0)], ne)?;
    Ok(Value::from_bool(!equal.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_integer_coerce, |env, integer, args, _, _, ne| {
    use crate::object::{nat_rust_value_type, FLOAT, INTEGER, STRING};
    let mut other = args.get(0);
    let other_type = unsafe { nat_rust_value_type(other) };
    let pair = if other_type == INTEGER {
        [other, integer]
    } else if other_type == STRING {
        [crate::send_with_arguments(env, integer, c"Float", &[other], ne)?, crate::send_with_arguments(env, integer, c"to_f", &[], ne)?]
    } else {
        if !other.is_nil() && other_type != FLOAT && crate::responds_to(env, other, c"to_f", ne)? {
            other = crate::send_with_arguments(env, other, c"to_f", &[], ne)?;
        }
        if unsafe { nat_rust_value_type(other) } != FLOAT {
            let message = crate::format_start(c"can't convert ", ne)?;
            let inspected = crate::send_with_arguments(env, other, c"inspect", &[], ne)?;
            crate::send_with_arguments(env, message, c"<<", &[inspected], ne)?;
            crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" into Float", ne)?], ne)?;
            let class = crate::top_level_constant(env, c"TypeError", ne)?;
            let exception = crate::send_with_arguments(env, class, c"new", &[message], ne)?;
            return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
        }
        [other, crate::send_with_arguments(env, integer, c"to_f", &[], ne)?]
    };
    let (handle, result) = crate::array_object::ArrayHandle::create(2, ne)?;
    let _lock = crate::gc::GcLock::new();
    let mut index = 0;
    while let Some(&value) = pair.get(index) {
        unsafe { handle.push_locked(value) };
        index = index.wrapping_add(1);
    }
    Ok(result)
});

unsafe fn invalid_integer_radix(env: *mut c_void, radix: c_int, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Text(b"invalid radix "), Part::Integer(radix as i64)], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn integer_shift_too_wide(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"RangeError", &[Part::Text(b"shift width too big")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn integer_sqrt_domain_error(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"Math::DomainError", &[Part::Text(b"Numerical argument is out of domain - \"isqrt\"")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_integer_text_string(bytes: *const u8, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let ascii = unsafe { crate::string_object::nat_rust_ascii_encoding() };
    unsafe { write_value_outcome(crate::string_object::string_from_bytes(bytes, length, ascii, native_exception), payload) }
}

unsafe fn nat_rust_integer_comparison_error(env: *mut c_void, right: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = crate::errors::raise(
        env, c"ArgumentError", &[Part::Text(b"comparison of Integer with "), Part::DescribeSymbol(right), Part::Text(b" failed")], native_exception,
    );
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_integer_iteration_past_endpoint(
    env: *mut c_void, current: Value, endpoint: Value, descending: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = crate::send_with_arguments(env, current, if descending { c"<" } else { c">" }, &[endpoint], native_exception)
        .map(|result| u64::from(result.is_truthy()));
    unsafe { crate::write_outcome(outcome, payload) }
}

// (endpoint - start).div(±1) + 1, for endpoints that aren't Integers.
unsafe fn nat_rust_integer_iteration_dynamic_size(
    env: *mut c_void, start: Value, endpoint: Value, descending: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let span = crate::send_with_arguments(env, endpoint, c"-", &[start], native_exception)?;
        let step = Value::from_fixnum(if descending { -1 } else { 1 });
        let quotient = crate::send_with_arguments(env, span, c"div", &[step], native_exception)?;
        crate::send_with_arguments(env, quotient, c"+", &[Value::from_fixnum(1)], native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn integer_coercion_error<T>(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<T> {
    use crate::errors::Part;
    let description = if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::FLOAT { Part::Inspect(value) } else { Part::DescribeSymbol(value) };
    crate::errors::raise(env, c"TypeError", &[description, Part::Text(b" can't be coerced into Integer")], native_exception)
}

// Sends a bitwise operator to a coerced left operand, which must respond
// to it.
fn bitwise_delegate(env: *mut c_void, left: Value, right: Value, name: &CStr, original: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if !crate::responds_to(env, left, name, native_exception)? {
        return integer_coercion_error(env, original, native_exception);
    }
    crate::send_with_arguments(env, left, name, &[right], native_exception)
}

unsafe fn nat_rust_chr_encoding_kind(encoding: *mut c_void) -> CharacterEncoding {
    match unsafe { crate::string_object::encoding_number(encoding) } {
        2 => CharacterEncoding::Ascii,
        1 => CharacterEncoding::Binary,
        3 => CharacterEncoding::Utf8,
        _ => CharacterEncoding::Other,
    }
}

unsafe fn nat_rust_chr_codepoint_in_range(encoding: *mut c_void, codepoint: u32) -> bool {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    nat_rust_encoding_codepoint(unsafe { crate::string_object::encoding_number(encoding) }, CodepointOperation::InRange, i64::from(codepoint)) != 0
}

unsafe fn nat_rust_chr_valid_codepoint(encoding: *mut c_void, codepoint: u32) -> bool {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    nat_rust_encoding_codepoint(unsafe { crate::string_object::encoding_number(encoding) }, CodepointOperation::Valid, i64::from(codepoint)) != 0
}

unsafe fn nat_rust_chr_error(env: *mut c_void, codepoint: i64, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = if encoding.is_null() {
        crate::errors::raise(env, c"RangeError", &[Part::Integer(codepoint), Part::Text(b" out of char range")], native_exception)
    } else {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        let mut hex = [0u8; 10];
        let mut start = hex.len();
        let mut rest = codepoint as u32;
        loop {
            start = start.wrapping_sub(1);
            if let Some(slot) = hex.get_mut(start) {
                *slot = DIGITS.get((rest & 15) as usize).copied().unwrap_or(b'0');
            }
            rest >>= 4;
            if rest == 0 || start <= 2 {
                break;
            }
        }
        start = start.wrapping_sub(2);
        if let Some(slot) = hex.get_mut(start) {
            *slot = b'0';
        }
        if let Some(slot) = hex.get_mut(start.wrapping_add(1)) {
            *slot = b'x';
        }
        let digits = hex.get(start..).unwrap_or(&[]);
        let name = unsafe { crate::string_object::nat_rust_encoding_name_of(encoding) };
        crate::errors::raise(
            env, c"RangeError", &[Part::Text(b"invalid codepoint "), Part::Text(digits), Part::Text(b" in "), Part::CPointer(name)], native_exception,
        )
    };
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_chr_from_bytes(bytes: *const u8, length: usize, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::string_object::string_from_bytes(bytes, length, encoding, native_exception), payload) }
}

unsafe fn nat_rust_encode_chr(encoding: *mut c_void, codepoint: u32, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut bytes = [0u8; 8];
    let length = unsafe { crate::encoding::nat_rust_encoding_encode(crate::string_object::encoding_number(encoding), i64::from(codepoint), bytes.as_mut_ptr()) };
    unsafe { write_value_outcome(crate::string_object::string_from_bytes(bytes.as_ptr(), length, encoding, native_exception), payload) }
}

unsafe extern "C" fn times_size_block(env: *mut c_void, receiver: Value, limit: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(iteration_size(env, receiver, limit, IntegerIteration::Times, native_exception), payload) }
}

unsafe extern "C" fn upto_size_block(env: *mut c_void, receiver: Value, limit: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(iteration_size(env, receiver, limit, IntegerIteration::Upto, native_exception), payload) }
}

unsafe extern "C" fn downto_size_block(env: *mut c_void, receiver: Value, limit: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(iteration_size(env, receiver, limit, IntegerIteration::Downto, native_exception), payload) }
}

/// A Ruby value as a C int, with MRI's RangeError messages.
pub(crate) fn int_value(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<c_int> {
    let number = integer_to_i64(env, value, native_exception)?;
    match c_int::try_from(number) {
        Ok(number) => Ok(number),
        Err(_) => crate::errors::raise(
            env, c"RangeError",
            &[
                crate::errors::Part::Text(b"integer "),
                crate::errors::Part::Integer(number),
                crate::errors::Part::Text(if number < 0 { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" }),
            ],
            native_exception,
        ),
    }
}

/// The precision argument of round, floor, ceil, and truncate.
///
/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_rounding_precision(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_outcome(int_value(env, value, native_exception).map(|number| i64::from(number) as u64), payload) }
}

/// The `half:` option of round as a DecimalRounding tag: nil, :up, :down,
/// or :even, as a Symbol or String in any case.
///
/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_rounding_mode(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        if value.is_nil() {
            return Ok(DecimalRounding::HalfUp as u64);
        }
        let text = if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::SYMBOL {
            crate::symbol_object::symbol_to_s(value, native_exception)?
        } else {
            crate::string_object::try_convert_string(env, value, native_exception)?
        };
        if !text.is_nil() {
            let string = text.to_bits() as *mut c_void;
            let encoding = unsafe { crate::string_object::string_encoding(string) };
            if !crate::encoding::is_ascii_compatible(unsafe { crate::string_object::encoding_number(encoding) }) {
                use crate::errors::Part;
                return crate::errors::raise(env, c"Encoding::CompatibilityError", &[Part::Text(b"ASCII incompatible encoding: "), Part::CPointer(unsafe { crate::string_object::nat_rust_encoding_name_of(encoding) })], native_exception);
            }
            let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(string), crate::string_object::string_length_at(string)) };
            let names: [(&[u8], DecimalRounding); 3] = [(b"up", DecimalRounding::HalfUp), (b"down", DecimalRounding::HalfDown), (b"even", DecimalRounding::HalfEven)];
            let mut entry = 0;
            while let Some(&(name, mode)) = names.get(entry) {
                entry = entry.wrapping_add(1);
                if name.len() != length {
                    continue;
                }
                let mut index = 0;
                let mut same = true;
                while let Some(&expected) = name.get(index) {
                    if !unsafe { bytes.add(index).read() }.eq_ignore_ascii_case(&expected) {
                        same = false;
                        break;
                    }
                    index = index.wrapping_add(1);
                }
                if same {
                    return Ok(mode as u64);
                }
            }
        }
        crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"invalid rounding mode: "), crate::errors::Part::Display(value)], native_exception)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}
