use crate::object::Gc;
// Random, using MRI's Mersenne Twister so seeded sequences match CRuby.

use crate::{
    float_object::{box_float, float_operand},
    integer_methods::box_integer_magnitude,
    responds_to, send_operation, send_without_arguments,
    string_object::{allocate_sized_string, nat_rust_binary_encoding, range_endpoints},
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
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

fn random_error(env: *mut c_void, error: RandomError, value: Value) -> RubyResult<Value> {
    random_error_status(env, error, value)
}

fn is_numeric_class(value: Value) -> bool {
    value.as_fixnum().is_some() || float_operand(value).is_some() || crate::object::is_integer(value)
}

fn integer_operand(env: *mut c_void, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => random_error(env, RandomError::InvalidArgumentText, value).map(|_| 0),
    }
}

fn random_range(
    env: *mut c_void, generator: &mut MersenneTwister, argument: Value, ) -> RubyResult<Value> {
    let Some((begin, end, exclusive)) = range_endpoints(argument) else {
        return Ok(Value::NIL);
    };
    if !is_numeric_class(begin) || !is_numeric_class(end) {
        return random_offset(env, generator, argument, begin, end, exclusive);
    }
    if send_operation(env, begin, c">", end)?.is_truthy() {
        return random_error(env, RandomError::InvalidArgument, argument);
    }
    if float_operand(begin).is_some() || float_operand(end).is_some() {
        let low = match float_operand(begin) {
            Some(number) => number,
            None => integer_operand(env, begin)? as f64,
        };
        let high = match float_operand(end) {
            Some(number) => number,
            None => integer_operand(env, end)? as f64,
        };
        return box_float(generator.next_f64() * (high - low) + low);
    }
    let low = integer_operand(env, begin)?;
    let mut high = integer_operand(env, end)?;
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
    ) -> RubyResult<Value> {
    if !responds_to(env, end, c"-")? {
        integer_operand(env, argument)?;
        return random_error(env, RandomError::BadRange, argument);
    }
    let span = send_operation(env, end, c"-", begin)?;
    let offset = if float_operand(span).is_none() && responds_to(env, span, c"to_int")? {
        let mut limit = integer_operand(env, span)?;
        if exclusive {
            limit = limit.wrapping_sub(1);
        }
        if limit < 0 {
            return Ok(Value::NIL);
        }
        Value::from_fixnum(generator.limited(limit as u64) as i64)
    } else {
        let width = coerce_value(env, span, ValueConversion::Float)?;
        let width = float_operand(width).unwrap_or(0.0);
        box_float(generator.next_f64() * width)?
    };
    send_operation(env, begin, c"+", offset)
}

fn random_value(
    env: *mut c_void, generator: &mut MersenneTwister, argument: Option<Value>, ) -> RubyResult<Value> {
    let Some(argument) = argument else {
        return box_float(generator.next_f64());
    };
    if let Some(maximum) = float_operand(argument) {
        if maximum <= 0.0 {
            return random_error(env, RandomError::InvalidArgument, argument);
        }
        return box_float(generator.next_f64() * maximum);
    }
    if range_endpoints(argument).is_some() {
        return random_range(env, generator, argument);
    }
    if argument.as_fixnum().is_none() && crate::object::is_integer(argument) {
        if send_operation(env, argument, c"<", Value::from_fixnum(0))?.is_truthy() {
            return random_error(env, RandomError::InvalidArgumentText, argument);
        }
        let fraction = box_float(generator.next_f64())?;
        let product = send_operation(env, argument, c"*", fraction)?;
        return send_without_arguments(env, product, c"to_i");
    }
    if argument.is_nil() {
        return random_error(env, RandomError::InvalidArgumentText, argument);
    }
    let maximum = integer_operand(env, argument)?;
    if maximum <= 0 {
        return random_error(env, RandomError::InvalidArgument, argument);
    }
    let value = generator.limited(maximum.wrapping_sub(1) as u64);
    box_integer_magnitude(value, false)
}

/// Fill a binary string from little-endian 32-bit draws (rb_random_bytes).
///
/// # Safety
///
/// The environment and generator are live.
pub(crate) unsafe fn nat_rust_random_bytes(
    env: *mut c_void, generator: *mut MersenneTwister, size: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let length = integer_operand(env, size)?;
        if length < 0 {
            return random_error(env, RandomError::NegativeSize, size);
        }
        let length = length as usize;
        let (string, bytes) = allocate_sized_string(length, unsafe { nat_rust_binary_encoding() })?;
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
    outcome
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

impl Gc<RandomObject> {
    fn state(&self) -> *mut RandomState {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).state) }
    }

    fn seed(&self) -> i64 {
        unsafe { (*self.state()).seed }
    }

    // Null until the Random is seeded.
    fn generator(&self) -> *mut MersenneTwister {
        unsafe { (*self.state()).generator }
    }

    fn reseed(&self, seed: i64) {
        let state = self.state();
        unsafe {
            nat_rust_random_drop((*state).generator);
            (*state).seed = seed;
            (*state).generator = nat_rust_random_create(seed);
        }
    }
}

fn random_of(env: *mut c_void, random: Value) -> RubyResult<Gc<RandomObject>> {
    match Gc::<RandomObject>::from_value(random) {
        Some(random) => Ok(random),
        None => {
            use crate::errors::{raise, Part};
            raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(random), Part::Text(b" (expected Random)")])
        }
    }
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

fn native_seed(env: *mut c_void, value: Value, range_message: &core::ffi::CStr) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(seed) => Ok(seed),
        None => crate::integer_methods::integer_error(env, c"RangeError", range_message),
    }
}

// Random.new(seed = Random.new_seed); a Float seed is truncated.
fn initialize(env: *mut c_void, random: Value, seed: Option<Value>) -> RubyResult<Value> {
    let seed = match seed {
        None => new_seed(),
        Some(value) => {
            let float = crate::top_level_constant(env, c"Float")?;
            let value = if crate::send_with_arguments(env, value, c"is_a?", &[float])?.is_truthy() {
                send_without_arguments(env, value, c"to_i")?
            } else {
                value
            };
            native_seed(env, value, c"bignum too big to convert into 'long'")?
        }
    };
    random_of(env, random)?.reseed(seed);
    Ok(random)
}

fn srand(env: *mut c_void, seed: Option<Value>) -> RubyResult<Value> {
    let seed = match seed {
        Some(value) => native_seed(env, value, c"bignum too big to convert into 'long long int'")?,
        None => new_seed(),
    };
    let random = crate::top_level_constant(env, c"Random")?;
    let name = crate::value::intern_method_name(c"DEFAULT")?;
    let default = crate::send_with_arguments(env, random, c"const_get", &[name])?;
    let default = random_of(env, default)?;
    let old_seed = default.seed();
    default.reseed(seed);
    Ok(Value::from_fixnum(old_seed))
}

fn urandom(env: *mut c_void, size: Value) -> RubyResult<Value> {
    let length = integer_operand(env, size)?;
    if length < 0 {
        return random_error(env, RandomError::NegativeSize, size);
    }
    let length = length as usize;
    let (string, bytes) = allocate_sized_string(length, unsafe { nat_rust_binary_encoding() })?;
    if length > 0 && !fill_entropy(bytes, length) {
        extern "C" {
            #[cfg_attr(target_os = "macos", link_name = "__error")]
            fn __errno_location() -> *mut core::ffi::c_int;
        }
        let code = unsafe { *__errno_location() } as i64;
        let class = crate::top_level_constant(env, c"SystemCallError")?;
        let exception = crate::send_with_arguments(env, class, c"exception", &[Value::from_fixnum(code)])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    Ok(string)
}

fn optional(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 { Some(args.get(0)) } else { None }
}

crate::rust_method::rust_method!(nat_rust_random_new_seed, |_, _, _, _, _| Ok(Value::from_fixnum(new_seed())));
crate::rust_method::rust_method!(nat_rust_random_srand, |env, _, args, _, _| srand(env, optional(&args)));
crate::rust_method::rust_method!(nat_rust_random_urandom, |env, _, args, _, _| urandom(env, args.get(0)));
crate::rust_method::rust_method!(nat_rust_random_initialize, |env, random, args, _, _| initialize(env, random, optional(&args)));
crate::rust_method::rust_method!(nat_rust_random_bytes_method, |env, random, args, _, _| {
    let generator = random_of(env, random)?.generator();
    unsafe { nat_rust_random_bytes(env, generator, args.get(0)) }
});
crate::rust_method::rust_method!(nat_rust_random_rand_method, |env, random, args, _, _| {
    let generator = unsafe { &mut *random_of(env, random)?.generator() };
    random_value(env, generator, optional(&args))
});
crate::rust_method::rust_method!(nat_rust_random_seed, |env, random, _, _, _| Ok(Value::from_fixnum(random_of(env, random)?.seed())));

/// Seeds a new Random from entropy, for Random::DEFAULT.
///
/// # Safety
///
/// The Random is live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_random_seed_from_entropy(random: Value) {
    if let Some(random) = Gc::<RandomObject>::from_value(random) {
        random.reseed(new_seed());
    }
}

fn random_error_status(env: *mut c_void, error: RandomError, value: Value) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RandomError::InvalidArgument => raise(env, c"ArgumentError", &[Part::Text(b"invalid argument - "), Part::Inspect(value)]),
        RandomError::InvalidArgumentText => raise(env, c"ArgumentError", &[Part::Text(b"invalid argument - "), Part::Display(value)]),
        RandomError::BadRange => raise(env, c"ArgumentError", &[Part::Text(b"bad value for range")]),
        RandomError::NegativeSize => raise(env, c"ArgumentError", &[Part::Text(b"negative string size (or size too big)")]),
    };
    outcome
}

#[repr(C)]
struct RandomObject {
    base: crate::object::RObject,
    state: RandomState,
}

const _: () = assert!(core::mem::offset_of!(RandomObject, state) == 48);
const _: () = assert!(core::mem::size_of::<RandomObject>() == 48 + core::mem::size_of::<RandomState>());

unsafe impl crate::object::ObjectType for RandomObject {
    const TYPE: core::ffi::c_int = 29;
}

fn allocate_random(klass: *mut c_void) -> crate::RubyResult<Value> {
    Gc::<RandomObject>::allocate_cell(klass).map(|random| random.value())
}

/// Random.allocate. The generator is created when the Random is seeded.
///
pub(crate) fn construct_random(klass: Value) -> RubyResult<Value> {
    allocate_random(klass.to_bits() as *mut c_void)
}

/// A copy of a Random with its own copy of the generator, for dup and clone.
///
/// # Safety
///
/// `source` must be a live Random.
pub(crate) unsafe fn copy_random(_: *mut c_void, source: Value) -> RubyResult<Value> {
    let Some(source) = Gc::<RandomObject>::from_value(source) else {
        return Ok(source);
    };
    let copy = Gc::<RandomObject>::allocate_cell(core::ptr::null_mut())?;
    unsafe {
        crate::object::nat_rust_copy_object_data(
            crate::object::object_header(copy.as_ptr().cast()),
            crate::object::object_header(source.as_ptr().cast()),
        );
        copy.state().write(RandomState { seed: source.seed(), generator: nat_rust_random_copy(source.generator()) });
    }
    Ok(copy.value())
}

/// Random::DEFAULT, seeded from the system's entropy, for startup.
///
/// # Safety
///
/// `klass` must be the Random class.
#[no_mangle]
unsafe extern "C" fn nat_rust_create_default_random(klass: Value) -> Value {
    match allocate_random(klass.to_bits() as *mut c_void) {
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

/// # Safety
///
/// `object` is a Random being destroyed by the collector.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_random_drop((*object.cast::<RandomObject>()).state.generator) };
}
