//! Heap Integers too large for a fixnum. A bignum is an object header
//! followed by the vendored library's `bigint` (include/natalie/bigint.h).

use crate::Value;
use core::ffi::{c_int, c_void};

#[repr(C)]
pub(crate) struct Bigint {
    pub(crate) words: *mut u32,
    pub(crate) neg: c_int,
    pub(crate) size: c_int,
    pub(crate) capacity: c_int,
}

#[repr(C)]
struct BignumObject {
    base: crate::object::RObject,
    data: Bigint,
}

unsafe impl crate::object::ObjectType for BignumObject {
    const TYPE: core::ffi::c_int = crate::object::BIGINT;
}

const _: () = assert!(core::mem::offset_of!(BignumObject, data) == 48);
const _: () = assert!(core::mem::size_of::<BignumObject>() == 48 + core::mem::size_of::<Bigint>());
const BIGINT: c_int = 2;

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn strtod(text: *const core::ffi::c_char, end: *mut *mut core::ffi::c_char) -> f64;
    fn bigint_init(value: *mut Bigint) -> *mut Bigint;
    fn bigint_free(value: *mut Bigint);
    fn bigint_reserve(value: *mut Bigint, capacity: c_int) -> *mut Bigint;
    fn bigint_raw_truncate(words: *const u32, count: c_int) -> c_int;
    fn bigint_cmp(left: *const Bigint, right: *const Bigint) -> c_int;
    fn bigint_add(destination: *mut Bigint, left: *const Bigint, right: *const Bigint) -> *mut Bigint;
    fn bigint_sub(destination: *mut Bigint, left: *const Bigint, right: *const Bigint) -> *mut Bigint;
    fn bigint_mul(destination: *mut Bigint, left: *const Bigint, right: *const Bigint) -> *mut Bigint;
    fn bigint_div_mod(quotient: *mut Bigint, remainder: *mut Bigint, numerator: *const Bigint, denominator: *const Bigint) -> *mut Bigint;
    fn bigint_shift_left(destination: *mut Bigint, source: *const Bigint, shift: u64) -> *mut Bigint;
    fn bigint_get_bit(source: *const Bigint, index: u32) -> u32;
    fn bigint_bitlength(source: *const Bigint) -> c_int;
    fn bigint_count_trailing_zeros(source: *const Bigint) -> c_int;
    fn bigint_from_str_base(destination: *mut Bigint, text: *const core::ffi::c_char, base: c_int) -> *mut Bigint;
    fn bigint_write_size(source: *const Bigint, base: f64) -> c_int;
    fn bigint_write_base(destination: *mut u8, length: *mut c_int, source: *const Bigint, base: u32, zero_terminate: c_int) -> *mut u8;
}

const MAX_FIXNUM: i64 = (1 << 62) - 1;

/// A bigint this code owns and frees.
pub(crate) struct Owned(Bigint);

impl Owned {
    pub(crate) fn new() -> Self {
        let mut value = Bigint { words: core::ptr::null_mut(), neg: 0, size: 0, capacity: 0 };
        unsafe { bigint_init(&mut value) };
        Self(value)
    }

    pub(crate) fn from_i64(number: i64) -> Self {
        let magnitude = number.unsigned_abs();
        let words = [magnitude as u32, (magnitude >> 32) as u32];
        unsafe { Self::from_words(words.as_ptr(), 2, number < 0) }
    }

    /// # Safety
    ///
    /// `words` points to `count` readable limbs.
    pub(crate) unsafe fn from_words(words: *const u32, count: usize, negative: bool) -> Self {
        let mut value = Self::new();
        let count = unsafe { bigint_raw_truncate(words, count as c_int) };
        if count > 0 {
            unsafe {
                bigint_reserve(&mut value.0, count);
                memcpy(value.0.words.cast(), words.cast(), (count as usize).wrapping_mul(4));
            }
            value.0.size = count;
            value.0.neg = c_int::from(negative);
        }
        value
    }

    // An integral f64, which must be finite.
    pub(crate) fn from_f64(number: f64) -> Self {
        if number.abs() < 9.2e18 {
            return Self::from_i64(number as i64);
        }
        let bits = number.to_bits();
        let mantissa = (bits & ((1 << 52) - 1)) | (1 << 52);
        let exponent = (((bits >> 52) & 0x7ff) as i64).wrapping_sub(1075);
        let base = Self::from_i64(if number < 0.0 { (mantissa as i64).wrapping_neg() } else { mantissa as i64 });
        base.shifted_left(exponent as u64)
    }

    /// # Safety
    ///
    /// `text` is a NUL-terminated string.
    pub(crate) unsafe fn parse(text: *const core::ffi::c_char, base: c_int) -> Self {
        let mut value = Self::new();
        unsafe { bigint_from_str_base(&mut value.0, text, base) };
        value
    }

    pub(crate) fn shifted_left(&self, distance: u64) -> Self {
        let mut result = Self::new();
        unsafe { bigint_shift_left(&mut result.0, &self.0, distance) };
        result
    }

    pub(crate) fn pointer(&self) -> *const Bigint {
        &self.0
    }

    /// A fixnum when the value fits, else a bignum.
    pub(crate) fn into_value(mut self) -> Value {
        if self.0.size <= 2 {
            let low = if self.0.size > 0 { u64::from(unsafe { self.0.words.read() }) } else { 0 };
            let high = if self.0.size > 1 { u64::from(unsafe { self.0.words.add(1).read() }) } else { 0 };
            let magnitude = low | (high << 32);
            let negative = self.0.neg != 0;
            if magnitude <= MAX_FIXNUM as u64 || (negative && magnitude == MAX_FIXNUM as u64 + 1) {
                let number = if negative { (magnitude as i64).wrapping_neg() } else { magnitude as i64 };
                return Value::from_fixnum(number);
            }
        }
        Value::from_bits(unsafe { box_bigint(&mut self.0) } as u64)
    }

    /// The digits in `base`, with a leading "-" when negative, in a malloc'd
    /// buffer the caller frees.
    /// # Safety
    ///
    /// `source` is a live bigint.
    pub(crate) unsafe fn digits(source: *const Bigint, base: u32) -> (*mut u8, usize) {
        let mut length = unsafe { bigint_write_size(source, f64::from(base)) };
        let buffer = unsafe { malloc(length as usize) }.cast::<u8>();
        if buffer.is_null() {
            crate::abort();
        }
        unsafe { bigint_write_base(buffer, &mut length, source, base, 1) };
        (buffer, (length.max(1) as usize).wrapping_sub(1))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { bigint_free(&mut self.0) };
    }
}

/// An Integer as a bigint: a bignum's own payload, or a fixnum converted.
pub(crate) enum Operand {
    Converted(Owned),
    Payload(*const Bigint),
}

impl Operand {
    pub(crate) fn of(value: Value) -> Self {
        match value.as_fixnum() {
            Some(number) => Self::Converted(Owned::from_i64(number)),
            None => Self::Payload(bignum_data(value.to_bits() as *const c_void)),
        }
    }

    pub(crate) fn pointer(&self) -> *const Bigint {
        match self {
            Self::Converted(owned) => owned.pointer(),
            Self::Payload(pointer) => *pointer,
        }
    }
}

pub(crate) enum Arithmetic {
    Add,
    Subtract,
    Multiply,
}

pub(crate) fn arithmetic(left: Value, right: Value, operation: Arithmetic) -> Value {
    let (left, right) = (Operand::of(left), Operand::of(right));
    let mut result = Owned::new();
    unsafe {
        match operation {
            Arithmetic::Add => bigint_add(&mut result.0, left.pointer(), right.pointer()),
            Arithmetic::Subtract => bigint_sub(&mut result.0, left.pointer(), right.pointer()),
            Arithmetic::Multiply => bigint_mul(&mut result.0, left.pointer(), right.pointer()),
        }
    };
    result.into_value()
}

/// Truncating division: (quotient, remainder).
pub(crate) fn truncated_divmod(left: Value, right: Value) -> (Value, Value) {
    let (left, right) = (Operand::of(left), Operand::of(right));
    let (mut quotient, mut remainder) = (Owned::new(), Owned::new());
    unsafe { bigint_div_mod(&mut quotient.0, &mut remainder.0, left.pointer(), right.pointer()) };
    (quotient.into_value(), remainder.into_value())
}

pub(crate) fn compare(left: Value, right: Value) -> i32 {
    let (left, right) = (Operand::of(left), Operand::of(right));
    unsafe { bigint_cmp(left.pointer(), right.pointer()) }.signum()
}

/// Bit `index` of a bignum's magnitude.
pub(crate) fn magnitude_bit(bignum: Value, index: u32) -> bool {
    unsafe { bigint_get_bit(bignum_data(bignum.to_bits() as *const c_void), index) != 0 }
}

/// A bignum's bit length, and whether it's a negative power of two.
pub(crate) fn magnitude_bits(bignum: Value) -> (u32, bool) {
    let data = bignum_data(bignum.to_bits() as *const c_void);
    let width = unsafe { bigint_bitlength(data) };
    let negative_power_of_two = unsafe { (*data).neg != 0 && bigint_count_trailing_zeros(data) == width.wrapping_sub(1) };
    (width as u32, negative_power_of_two)
}

/// A bignum's words, least significant first, and its sign.
pub(crate) fn words(bignum: Value) -> (*const u32, usize, bool) {
    let data = unsafe { &*bignum_data(bignum.to_bits() as *const c_void) };
    (data.words, data.size as usize, data.neg != 0)
}

/// How a finite f64 compares with an Integer.
pub(crate) fn compare_float(number: f64, integer: Value) -> i32 {
    let whole = crate::sys::trunc(number);
    let integral = Owned::from_f64(whole);
    let other = Operand::of(integer);
    let order = unsafe { bigint_cmp(integral.pointer(), other.pointer()) }.signum();
    if order != 0 {
        return order;
    }
    i32::from(number > whole).wrapping_sub(i32::from(number < whole))
}

/// `coefficient` × 10^-`precision`, rounded the way strtod reads it.
pub(crate) fn decimal_float(coefficient: Value, precision: u32) -> f64 {
    let operand = Operand::of(coefficient);
    let (digits, length) = unsafe { Owned::digits(operand.pointer(), 10) };
    let mut text = crate::byte_buffer::Bytes::new();
    text.extend(unsafe { &*core::ptr::slice_from_raw_parts(digits, length) });
    unsafe { free(digits.cast()) };
    text.extend(b"e-");
    let mut scale = [0u8; 10];
    let mut start = scale.len();
    let mut rest = precision;
    loop {
        start = start.wrapping_sub(1);
        if let Some(slot) = scale.get_mut(start) {
            *slot = b'0'.wrapping_add((rest % 10) as u8);
        }
        rest /= 10;
        if rest == 0 || start == 0 {
            break;
        }
    }
    text.extend(scale.get(start..).unwrap_or(&[]));
    text.push(0);
    unsafe { strtod(text.as_ptr().cast(), core::ptr::null_mut()) }
}

/// The words of a Bignum; aborts for anything else.
pub(crate) fn bignum_data(bignum: *const c_void) -> *mut Bigint {
    let Some(object) = crate::object::Gc::<BignumObject>::from_value_of_types(Value::from_bits(bignum as u64), &[crate::object::BIGINT])
    else {
        crate::abort()
    };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *mut Bigint }
}

/// A bignum that takes over `source`'s words, leaving `source` empty.
///
/// # Safety
///
/// `source` must be an initialized bigint.
unsafe fn box_bigint(source: *mut Bigint) -> *mut c_void {
    let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Integer);
    let Ok(cell) = crate::object::allocate_object(klass, BIGINT, core::mem::size_of::<BignumObject>()) else { crate::abort() };
    let cell = cell.cast::<c_void>();
    unsafe {
        bignum_data(cell).write(source.read());
        source.write(Bigint { words: core::ptr::null_mut(), neg: 0, size: 0, capacity: 0 });
    }
    cell
}

/// # Safety
///
/// `object` is a Bignum cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { bigint_free(bignum_data(object)) };
}

/// The 32-bit limbs (least significant first) and sign of the bignum
/// `bignum`. Borrowing the Value keeps the bignum reachable, and bignums
/// never change, so the limbs stay valid for the borrow.
pub(crate) fn limbs(bignum: &Value) -> (&[u32], bool) {
    let (words, length, negative) = words(*bignum);
    (unsafe { crate::encoding::raw_slice_of(words, length) }, negative)
}
