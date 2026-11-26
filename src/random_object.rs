// Random, using MRI's Mersenne Twister so seeded sequences match CRuby.

use crate::{
    float_object::{box_float, float_operand},
    integer_methods::box_integer_magnitude,
    read_value_outcome, responds_to, send_operation, send_without_arguments,
    string_object::{allocate_sized_string, nat_rust_binary_encoding, range_endpoints},
    value::{coerce_value, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::c_void;

const STATE_SIZE: usize = 624;
const SHIFT_SIZE: usize = 397;
const LAST_INDEX: usize = STATE_SIZE - 1;

#[repr(C)]
pub(crate) struct MersenneTwister {
    state: [u32; STATE_SIZE],
    index: usize,
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
}

impl MersenneTwister {
    fn word(&self, index: usize) -> u32 {
        self.state.get(index).copied().unwrap_or(0)
    }

    fn set(&mut self, index: usize, value: u32) {
        if let Some(slot) = self.state.get_mut(index) {
            *slot = value;
        }
    }

    fn init_genrand(&mut self, seed: u32) {
        self.set(0, seed);
        let mut index: usize = 1;
        while index < STATE_SIZE {
            let previous = self.word(index.wrapping_sub(1));
            self.set(index, 1_812_433_253u32.wrapping_mul(previous ^ (previous >> 30)).wrapping_add(index as u32));
            index = index.wrapping_add(1);
        }
        self.index = STATE_SIZE;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19_650_218);
        let length = key.len().max(1);
        let mut i: usize = 1;
        let mut j: usize = 0;
        let mut remaining = STATE_SIZE.max(length);
        while remaining > 0 {
            let previous = self.word(i.wrapping_sub(1));
            let mixed = (self.word(i) ^ (previous ^ (previous >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(key.get(j).copied().unwrap_or(0))
                .wrapping_add(j as u32);
            self.set(i, mixed);
            i = i.wrapping_add(1);
            j = j.wrapping_add(1);
            if i >= STATE_SIZE {
                self.set(0, self.word(LAST_INDEX));
                i = 1;
            }
            if j >= length {
                j = 0;
            }
            remaining = remaining.wrapping_sub(1);
        }
        remaining = LAST_INDEX;
        while remaining > 0 {
            let previous = self.word(i.wrapping_sub(1));
            let mixed = (self.word(i) ^ (previous ^ (previous >> 30)).wrapping_mul(1_566_083_941)).wrapping_sub(i as u32);
            self.set(i, mixed);
            i = i.wrapping_add(1);
            if i >= STATE_SIZE {
                self.set(0, self.word(LAST_INDEX));
                i = 1;
            }
            remaining = remaining.wrapping_sub(1);
        }
        self.set(0, 0x8000_0000);
        self.index = STATE_SIZE;
    }

    fn regenerate(&mut self) {
        let mut index: usize = 0;
        while index < STATE_SIZE {
            let next = if index.wrapping_add(1) < STATE_SIZE { index.wrapping_add(1) } else { 0 };
            let shifted = index.wrapping_add(SHIFT_SIZE);
            let shifted = if shifted < STATE_SIZE { shifted } else { shifted.wrapping_sub(STATE_SIZE) };
            let mixed = (self.word(index) & 0x8000_0000) | (self.word(next) & 0x7FFF_FFFF);
            let mut value = self.word(shifted) ^ (mixed >> 1);
            if mixed & 1 != 0 {
                value ^= 0x9908_B0DF;
            }
            self.set(index, value);
            index = index.wrapping_add(1);
        }
        self.index = 0;
    }

    pub(crate) fn next_u32(&mut self) -> u32 {
        if self.index >= STATE_SIZE {
            self.regenerate();
        }
        let mut value = self.word(self.index);
        self.index = self.index.wrapping_add(1);
        value ^= value >> 11;
        value ^= (value << 7) & 0x9D2C_5680;
        value ^= (value << 15) & 0xEFC6_0000;
        value ^ (value >> 18)
    }

    // A double in [0, 1) with 53 bits of randomness (genrand_res53).
    fn next_f64(&mut self) -> f64 {
        let high = (self.next_u32() >> 5) as f64;
        let low = (self.next_u32() >> 6) as f64;
        (high * 67_108_864.0 + low) * (1.0 / 9_007_199_254_740_992.0)
    }

    // A uniform integer in 0..=limit, drawing 32-bit words from the most
    // significant end and retrying values above the limit (limited_rand).
    fn limited(&mut self, limit: u64) -> u64 {
        if limit == 0 {
            return 0;
        }
        let mut mask = limit;
        mask |= mask >> 1;
        mask |= mask >> 2;
        mask |= mask >> 4;
        mask |= mask >> 8;
        mask |= mask >> 16;
        mask |= mask >> 32;
        'retry: loop {
            let mut value: u64 = 0;
            if mask >> 32 != 0 {
                value |= (self.next_u32() as u64) << 32;
                value &= mask;
                if value > limit {
                    continue 'retry;
                }
            }
            if mask & 0xFFFF_FFFF != 0 {
                value |= self.next_u32() as u64;
                value &= mask;
                if value > limit {
                    continue 'retry;
                }
            }
            return value;
        }
    }
}

/// Seed a new generator from the magnitude of `seed`, as MRI does.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_random_create(seed: i64) -> *mut MersenneTwister {
    let generator = unsafe { malloc(core::mem::size_of::<MersenneTwister>()) }.cast::<MersenneTwister>();
    if generator.is_null() {
        return generator;
    }
    let magnitude = seed.unsigned_abs();
    let key = [magnitude as u32, (magnitude >> 32) as u32];
    let length = if key[1] == 0 { 1 } else { 2 };
    let mut twister = MersenneTwister { state: [0; STATE_SIZE], index: STATE_SIZE };
    if length == 1 {
        twister.init_genrand(key[0]);
    } else {
        twister.init_by_array(&key);
    }
    unsafe { generator.write(twister) };
    generator
}

/// # Safety
///
/// The source is a live generator.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_copy(source: *const MersenneTwister) -> *mut MersenneTwister {
    let generator = unsafe { malloc(core::mem::size_of::<MersenneTwister>()) }.cast::<MersenneTwister>();
    if !generator.is_null() {
        unsafe { generator.write(source.read()) };
    }
    generator
}

/// # Safety
///
/// The generator came from this module and is not used afterward.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_drop(generator: *mut MersenneTwister) {
    unsafe { free(generator.cast()) };
}

#[repr(u8)]
#[allow(dead_code)] // The native bridge formats each error.
enum RandomError {
    InvalidArgument,
    InvalidArgumentText,
    BadRange,
    NegativeSize,
}

fn random_error(env: *mut c_void, error: RandomError, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { random_error_status(env, error, value, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn is_numeric_class(value: Value) -> bool {
    value.as_fixnum().is_some() || float_operand(value).is_some() || unsafe { crate::object::is_integer(value) }
}

fn integer_operand(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, native_exception)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => random_error(env, RandomError::InvalidArgumentText, value, native_exception).map(|_| 0),
    }
}

fn random_range(
    env: *mut c_void, generator: &mut MersenneTwister, argument: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((begin, end, exclusive)) = range_endpoints(argument) else {
        return Ok(Value::NIL);
    };
    if !is_numeric_class(begin) || !is_numeric_class(end) {
        return random_offset(env, generator, argument, begin, end, exclusive, native_exception);
    }
    if send_operation(env, begin, c">", end, native_exception)?.is_truthy() {
        return random_error(env, RandomError::InvalidArgument, argument, native_exception);
    }
    if float_operand(begin).is_some() || float_operand(end).is_some() {
        let low = match float_operand(begin) {
            Some(number) => number,
            None => integer_operand(env, begin, native_exception)? as f64,
        };
        let high = match float_operand(end) {
            Some(number) => number,
            None => integer_operand(env, end, native_exception)? as f64,
        };
        return box_float(generator.next_f64() * (high - low) + low, native_exception);
    }
    let low = integer_operand(env, begin, native_exception)?;
    let mut high = integer_operand(env, end, native_exception)?;
    if exclusive {
        high = high.wrapping_sub(1);
    }
    if high < low {
        return Ok(Value::NIL);
    }
    let offset = generator.limited(high.wrapping_sub(low) as u64);
    Ok(Value::from_fixnum(low.wrapping_add(offset as i64)))
}

// For other endpoint types, draw within `end - begin` and add the draw to
// `begin`, as MRI does.
fn random_offset(
    env: *mut c_void, generator: &mut MersenneTwister, argument: Value, begin: Value, end: Value, exclusive: bool,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    if !responds_to(env, end, c"-", native_exception)? {
        integer_operand(env, argument, native_exception)?;
        return random_error(env, RandomError::BadRange, argument, native_exception);
    }
    let span = send_operation(env, end, c"-", begin, native_exception)?;
    let offset = if float_operand(span).is_none() && responds_to(env, span, c"to_int", native_exception)? {
        let mut limit = integer_operand(env, span, native_exception)?;
        if exclusive {
            limit = limit.wrapping_sub(1);
        }
        if limit < 0 {
            return Ok(Value::NIL);
        }
        Value::from_fixnum(generator.limited(limit as u64) as i64)
    } else {
        let width = coerce_value(env, span, ValueConversion::Float, native_exception)?;
        let width = float_operand(width).unwrap_or(0.0);
        box_float(generator.next_f64() * width, native_exception)?
    };
    send_operation(env, begin, c"+", offset, native_exception)
}

fn random_value(
    env: *mut c_void, generator: &mut MersenneTwister, argument: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some(argument) = argument else {
        return box_float(generator.next_f64(), native_exception);
    };
    if let Some(maximum) = float_operand(argument) {
        if maximum <= 0.0 {
            return random_error(env, RandomError::InvalidArgument, argument, native_exception);
        }
        return box_float(generator.next_f64() * maximum, native_exception);
    }
    if range_endpoints(argument).is_some() {
        return random_range(env, generator, argument, native_exception);
    }
    if argument.as_fixnum().is_none() && unsafe { crate::object::is_integer(argument) } {
        if send_operation(env, argument, c"<", Value::from_fixnum(0), native_exception)?.is_truthy() {
            return random_error(env, RandomError::InvalidArgumentText, argument, native_exception);
        }
        let fraction = box_float(generator.next_f64(), native_exception)?;
        let product = send_operation(env, argument, c"*", fraction, native_exception)?;
        return send_without_arguments(env, product, c"to_i", native_exception);
    }
    if argument.is_nil() {
        return random_error(env, RandomError::InvalidArgumentText, argument, native_exception);
    }
    let maximum = integer_operand(env, argument, native_exception)?;
    if maximum <= 0 {
        return random_error(env, RandomError::InvalidArgument, argument, native_exception);
    }
    let value = generator.limited(maximum.wrapping_sub(1) as u64);
    box_integer_magnitude(value, false, native_exception)
}

/// # Safety
///
/// The environment and generator are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_rand(
    env: *mut c_void, generator: *mut MersenneTwister, argument: Value, has_argument: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let generator = unsafe { &mut *generator };
    let outcome = random_value(env, generator, has_argument.then_some(argument), native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// Fill a binary string from little-endian 32-bit draws (rb_random_bytes).
///
/// # Safety
///
/// The environment and generator are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_bytes(
    env: *mut c_void, generator: *mut MersenneTwister, size: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let length = integer_operand(env, size, native_exception)?;
        if length < 0 {
            return random_error(env, RandomError::NegativeSize, size, native_exception);
        }
        let length = length as usize;
        let (string, bytes) = allocate_sized_string(length, unsafe { nat_rust_binary_encoding() }, native_exception)?;
        let generator = unsafe { &mut *generator };
        let mut offset: usize = 0;
        while offset < length {
            let mut word = generator.next_u32();
            let mut byte: u32 = 0;
            while byte < 4 && offset < length {
                unsafe { bytes.wrapping_add(offset).write(word as u8) };
                word >>= 8;
                byte = byte.wrapping_add(1);
                offset = offset.wrapping_add(1);
            }
        }
        Ok(string)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[repr(C)]
struct RandomState {
    seed: i64,
    generator: *mut MersenneTwister,
}

extern "C" {
    #[cfg(target_os = "macos")]
    fn arc4random_buf(buffer: *mut c_void, length: usize);
    #[cfg(not(target_os = "macos"))]
    fn getrandom(buffer: *mut c_void, length: usize, flags: core::ffi::c_uint) -> isize;
}

fn random_state(random: Value) -> &'static mut RandomState {
    unsafe { &mut *random_state_address(random) }
}

fn fill_entropy(buffer: *mut u8, length: usize) -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { arc4random_buf(buffer.cast(), length) };
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        let result = unsafe { getrandom(buffer.cast(), length, 0) };
        result >= 0
    }
}

fn new_seed() -> i64 {
    let mut bytes = [0u8; 4];
    fill_entropy(bytes.as_mut_ptr(), 4);
    u32::from_le_bytes(bytes) as i64
}

fn reseed(random: Value, seed: i64) {
    let state = random_state(random);
    state.seed = seed;
    unsafe { nat_rust_random_drop(state.generator) };
    state.generator = nat_rust_random_create(seed);
}

fn native_seed(env: *mut c_void, value: Value, range_message: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, ne)?;
    match integer.as_fixnum() {
        Some(seed) => Ok(seed),
        None => crate::integer_methods::integer_error(env, c"RangeError", range_message, ne),
    }
}

// Random.new(seed = Random.new_seed); a Float seed is truncated.
fn initialize(env: *mut c_void, random: Value, seed: Option<Value>, ne: *mut c_void) -> RubyResult<Value> {
    let seed = match seed {
        None => new_seed(),
        Some(value) => {
            let float = crate::top_level_constant(env, c"Float", ne)?;
            let value = if crate::send_with_arguments(env, value, c"is_a?", &[float], ne)?.is_truthy() {
                send_without_arguments(env, value, c"to_i", ne)?
            } else {
                value
            };
            native_seed(env, value, c"bignum too big to convert into 'long'", ne)?
        }
    };
    reseed(random, seed);
    Ok(random)
}

fn srand(env: *mut c_void, seed: Option<Value>, ne: *mut c_void) -> RubyResult<Value> {
    let seed = match seed {
        Some(value) => native_seed(env, value, c"bignum too big to convert into 'long long int'", ne)?,
        None => new_seed(),
    };
    let random = crate::top_level_constant(env, c"Random", ne)?;
    let name = crate::value::intern_method_name(c"DEFAULT", ne)?;
    let default = crate::send_with_arguments(env, random, c"const_get", &[name], ne)?;
    let old_seed = random_state(default).seed;
    reseed(default, seed);
    Ok(Value::from_fixnum(old_seed))
}

fn urandom(env: *mut c_void, size: Value, ne: *mut c_void) -> RubyResult<Value> {
    let length = integer_operand(env, size, ne)?;
    if length < 0 {
        return random_error(env, RandomError::NegativeSize, size, ne);
    }
    let length = length as usize;
    let (string, bytes) = allocate_sized_string(length, unsafe { nat_rust_binary_encoding() }, ne)?;
    if length > 0 && !fill_entropy(bytes, length) {
        extern "C" {
            #[cfg_attr(target_os = "macos", link_name = "__error")]
            fn __errno_location() -> *mut core::ffi::c_int;
        }
        let code = unsafe { *__errno_location() } as i64;
        let class = crate::top_level_constant(env, c"SystemCallError", ne)?;
        let exception = crate::send_with_arguments(env, class, c"exception", &[Value::from_fixnum(code)], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    Ok(string)
}

fn optional(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 { Some(args.get(0)) } else { None }
}

crate::rust_method::rust_method!(nat_rust_random_new_seed, |_, _, _, _, _, _| Ok(Value::from_fixnum(new_seed())));
crate::rust_method::rust_method!(nat_rust_random_srand, |env, _, args, _, _, ne| srand(env, optional(&args), ne));
crate::rust_method::rust_method!(nat_rust_random_urandom, |env, _, args, _, _, ne| urandom(env, args.get(0), ne));
crate::rust_method::rust_method!(nat_rust_random_initialize, |env, random, args, _, _, ne| initialize(env, random, optional(&args), ne));
crate::rust_method::rust_method!(nat_rust_random_bytes_method, |env, random, args, _, _, ne| {
    let generator = random_state(random).generator;
    let mut detail = 0;
    let status = unsafe { nat_rust_random_bytes(env, generator, args.get(0), ne, &mut detail) };
    read_value_outcome(status, detail)
});
crate::rust_method::rust_method!(nat_rust_random_rand_method, |env, random, args, _, _, ne| {
    let generator = unsafe { &mut *random_state(random).generator };
    random_value(env, generator, optional(&args), ne)
});
crate::rust_method::rust_method!(nat_rust_random_seed, |_, random, _, _, _, _| Ok(Value::from_fixnum(random_state(random).seed)));

/// Seeds a new Random from entropy, for Random::DEFAULT.
///
/// # Safety
///
/// The Random is live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_seed_from_entropy(random: Value) {
    reseed(random, new_seed());
}

unsafe fn random_error_status(env: *mut c_void, error: RandomError, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RandomError::InvalidArgument => raise(env, c"ArgumentError", &[Part::Text(b"invalid argument - "), Part::Inspect(value)], native_exception),
        RandomError::InvalidArgumentText => raise(env, c"ArgumentError", &[Part::Text(b"invalid argument - "), Part::Display(value)], native_exception),
        RandomError::BadRange => raise(env, c"ArgumentError", &[Part::Text(b"bad value for range")], native_exception),
        RandomError::NegativeSize => raise(env, c"ArgumentError", &[Part::Text(b"negative string size (or size too big)")], native_exception),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// A Random is an object header followed by its RandomState. Rust lays the
// object out itself; there's no C++ class.
const RANDOM_STATE_OFFSET: usize = 48;
const RANDOM_SIZE: usize = RANDOM_STATE_OFFSET + core::mem::size_of::<RandomState>();
const RANDOM: core::ffi::c_int = 29;

unsafe fn random_state_address(random: Value) -> *mut RandomState {
    (random.to_bits() as *const u8).wrapping_add(RANDOM_STATE_OFFSET) as *mut RandomState
}

fn allocate_random(klass: *mut c_void, native_exception: *mut c_void) -> crate::RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, RANDOM, RANDOM_SIZE, native_exception)?;
    Ok(Value::from_bits(cell as u64))
}

/// Random.allocate. The generator is created when the Random is seeded.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_random(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_random(klass.to_bits() as *mut c_void, native_exception), payload) }
}

/// A copy of a Random with its own copy of the generator, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Random and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_random_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let copy = allocate_random(core::ptr::null_mut(), native_exception)?;
        let source_state = unsafe { &*random_state_address(source) };
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(copy.to_bits() as *const c_void),
                crate::object::object_header(source.to_bits() as *const c_void),
            );
            random_state_address(copy).write(RandomState {
                seed: source_state.seed,
                generator: nat_rust_random_copy(source_state.generator),
            });
        }
        Ok(copy)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

/// Random::DEFAULT, seeded from the system's entropy, for startup.
///
/// # Safety
///
/// `klass` must be the Random class.
#[no_mangle]
unsafe extern "C" fn nat_rust_create_default_random(klass: Value) -> Value {
    match allocate_random(klass.to_bits() as *mut c_void, core::ptr::null_mut()) {
        Ok(random) => {
            unsafe { nat_rust_random_seed_from_entropy(random) };
            random
        }
        Err(_) => {
            extern "C" {
                fn abort() -> !;
            }
            unsafe { abort() }
        }
    }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_random_drop((*random_state_address(Value::from_bits(object as u64))).generator) };
}
