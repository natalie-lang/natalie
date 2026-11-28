#![no_std]

#[path = "enumerator/arithmetic_sequence_object.rs"]
mod arithmetic_sequence_object;
mod args;
mod array_object;
mod array_packer;
mod array_storage;
mod backtrace;
#[path = "thread/backtrace/location_object.rs"]
mod backtrace_location;
mod block;
mod boolean_methods;
mod byte_buffer;
mod bsearch;
mod bignum;
mod class_object;
mod class_variables;
mod complex_object;
mod constant;
mod dir_object;
mod encoding;
mod env;
mod errors;
mod env_object;
mod etc_module;
mod float_object;
mod global_env;
mod global_variable_info;
mod exception_object;
mod fiber_object;
mod file_object;
mod gc;
mod hash_object;
mod iclass_object;
mod instance_variables;
mod io_buffer_object;
mod io_object;
mod ioutil;
mod integer_methods;
mod kernel_module;
mod lexical_scope;
mod llvm_runtime;
mod match_data_object;
mod math;
mod method;
mod method_object;
mod module_object;
mod native_profiler;
mod object;
mod once_cache;
mod onigmo;
mod proc_object;
mod process_module;
mod random_object;
mod rust_call;
mod rust_method;
mod range_object;
mod rational_object;
mod regexp_object;
mod signal_module;
mod string_buffer;
mod string_object;
mod string_unpacker;
mod symbol_object;
mod throw_catch_exception;
mod thread_group_object;
mod thread_object;
mod time_object;
mod top_level;
mod value;
mod void_p_object;

use args::{Args, ArgsSource};
use core::ffi::{c_char, c_void, CStr};
use value::{coerce_value, Value, ValueConversion};

// Keep the C ABI tags in sync with rust_runtime.hpp.
#[repr(u32)]
pub enum Status {
    Ok = 0,
    RubyException = 1,
    RubyThrow = 2,
    NativeException = 3,
}

pub enum RubyExit {
    Exception(u64),
    Throw(u64),
    NativeException,
}

pub type RubyResult<T> = Result<T, RubyExit>;

extern "C" {
    fn nat_rust_visit_cell(
        visitor: *mut c_void,
        child: *const c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_visit_value(
        visitor: *mut c_void,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

struct Block {
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
}

struct EvalScopeGuard<T> {
    slot: *mut *mut T,
    previous: *mut T,
}

impl<T> Drop for EvalScopeGuard<T> {
    fn drop(&mut self) {
        unsafe { self.slot.write(self.previous) };
    }
}

impl Block {
    // The handles must be valid whenever the block is called, and the
    // exception slot must point to an initialized C++ std::exception_ptr.
    unsafe fn new(env: *mut c_void, block: *mut c_void, native_exception: *mut c_void) -> Self {
        Self {
            env,
            block,
            native_exception,
        }
    }

    fn run(&mut self, arguments: &[Value]) -> RubyResult<Value> {
        self.run_with_receiver(arguments, None)
    }

    fn run_with_receiver(
        &mut self,
        arguments: &[Value],
        receiver: Option<Value>,
    ) -> RubyResult<Value> {
        let source = ArgsSource::tagged(arguments);
        let args = unsafe { Args::push(&source, arguments.len(), false, self.native_exception) }?;
        let mut payload = 0;
        let status = unsafe {
            nat_rust_yield(
                self.env,
                self.block,
                args.start(),
                args.len(),
                receiver.unwrap_or(Value::NIL),
                receiver.is_some(),
                self.native_exception,
                &mut payload,
            )
        };
        read_value_outcome(status, payload)
    }

    fn warn_overrides_default(&self) -> RubyResult<()> {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_warn_block_overrides_default(self.env, self.native_exception, &mut payload)
        };
        read_outcome(status, payload).map(|_| ())
    }
}

fn read_outcome(status: Status, payload: u64) -> RubyResult<u64> {
    match status {
        Status::Ok => Ok(payload),
        Status::RubyException => Err(RubyExit::Exception(payload)),
        Status::RubyThrow => Err(RubyExit::Throw(payload)),
        Status::NativeException => Err(RubyExit::NativeException),
    }
}

pub fn read_value_outcome(status: Status, payload: u64) -> RubyResult<Value> {
    read_outcome(status, payload).map(Value::from_bits)
}

// Keep the ABI tags in sync with rust_runtime.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum NumericComparison {
    Equal,
    Eql,
    Order,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl NumericComparison {
    pub(crate) fn method(self) -> &'static CStr {
        match self {
            Self::Equal => c"==",
            Self::Eql => c"eql?",
            Self::Order => c"<=>",
            Self::Less => c"<",
            Self::LessOrEqual => c"<=",
            Self::Greater => c">",
            Self::GreaterOrEqual => c">=",
        }
    }

    pub(crate) fn result(self, order: Option<core::cmp::Ordering>) -> Value {
        use core::cmp::Ordering;

        match self {
            Self::Order => order.map_or(Value::NIL, |order| Value::from_fixnum(order as i64)),
            Self::Equal | Self::Eql => Value::from_bool(order == Some(Ordering::Equal)),
            Self::Less => Value::from_bool(order == Some(Ordering::Less)),
            Self::Greater => Value::from_bool(order == Some(Ordering::Greater)),
            Self::LessOrEqual => Value::from_bool(matches!(order, Some(Ordering::Less | Ordering::Equal))),
            Self::GreaterOrEqual => Value::from_bool(matches!(order, Some(Ordering::Greater | Ordering::Equal))),
        }
    }
}

pub(crate) fn responds_to(
    env: *mut c_void, receiver: Value, method: &CStr, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let name = value::intern_method_name(method, native_exception)?;
    let hook = value::intern_method_name(c"respond_to?", native_exception)?;
    let mut detail = 0;
    let status = unsafe { value::nat_rust_value_respond_to(env, receiver, name, hook, true, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? != 0)
}

pub(crate) fn send_without_arguments(
    env: *mut c_void, receiver: Value, method: &CStr, native_exception: *mut c_void,
) -> RubyResult<Value> {
    send_with_arguments(env, receiver, method, &[], native_exception)
}

pub fn send_with_arguments(
    env: *mut c_void, receiver: Value, method: &CStr, arguments: &[Value], native_exception: *mut c_void,
) -> RubyResult<Value> {
    let name = value::intern_method_name(method, native_exception)?;
    let source = ArgsSource::tagged(arguments);
    let frame = unsafe { Args::push(&source, arguments.len(), false, native_exception) }?;
    unsafe {
        value::forward_send(
            env, receiver, name.to_bits() as *mut c_void, &frame, core::ptr::null_mut(), false, native_exception,
        )
    }
}

pub(crate) fn send_with_block(
    env: *mut c_void, receiver: Value, method: &CStr, arguments: &[Value], block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let name = value::intern_method_name(method, native_exception)?;
    let source = ArgsSource::tagged(arguments);
    let frame = unsafe { Args::push(&source, arguments.len(), false, native_exception) }?;
    unsafe { value::forward_send(env, receiver, name.to_bits() as *mut c_void, &frame, block.cast(), false, native_exception) }
}

pub(crate) fn send_frame_with_block(
    env: *mut c_void, receiver: Value, method: &CStr, frame: &Args, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let name = value::intern_method_name(method, native_exception)?;
    unsafe { value::forward_send(env, receiver, name.to_bits() as *mut c_void, frame, block, false, native_exception) }
}

pub(crate) fn send_frame(
    env: *mut c_void, receiver: Value, method: &CStr, frame: &Args, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let name = value::intern_method_name(method, native_exception)?;
    unsafe {
        value::forward_send(
            env, receiver, name.to_bits() as *mut c_void, frame, core::ptr::null_mut(), false, native_exception,
        )
    }
}

// Raises FrozenError for a frozen value. Mutating a chilled String instead
// warns that it will be frozen and unchills it.
pub(crate) fn assert_not_frozen(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let chilled = unsafe { object::is_string(value) && crate::string_object::string_is_chilled(value.to_bits() as *const c_void) };
    if unsafe { object::nat_rust_value_is_frozen(value) } {
        let message = frozen_message(env, value, native_exception)?;
        return errors::raise(env, c"FrozenError", &[errors::Part::Display(message)], native_exception);
    }
    if chilled {
        warn_chilled(env, value, native_exception)?;
        crate::string_object::unset_chilled(value);
    }
    Ok(())
}

/// Warns that a chilled String will be frozen in the future.
pub(crate) fn warn_chilled(env: *mut c_void, string: Value, native_exception: *mut c_void) -> RubyResult<()> {
    if crate::string_object::chilled_by_symbol(string) {
        errors::deprecation_warn(
            env,
            &[errors::Part::Text(b"string returned by :"), errors::Part::Display(string), errors::Part::Text(b".to_s will be frozen in the future")],
            native_exception,
        )
    } else {
        errors::deprecation_warn(env, &[errors::Part::Text(b"literal string will be frozen in the future")], native_exception)
    }
}

fn frozen_message(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let inspected = if responds_to(env, value, c"inspect", native_exception)? {
        send_with_arguments(env, value, c"inspect", &[], native_exception)?
    } else {
        crate::kernel_module::default_inspect(env, value, native_exception)?
    };
    let class = object::real_class(value);
    errors::message(
        env,
        &[errors::Part::Text(b"can't modify frozen "), errors::Part::Display(class), errors::Part::Text(b": "), errors::Part::Display(inspected)],
        native_exception,
    )
}

/// Raises FrozenError, naming `receiver` as its receiver, when `value` is
/// frozen.
pub(crate) fn assert_not_frozen_for(env: *mut c_void, value: Value, receiver: Value, native_exception: *mut c_void) -> RubyResult<()> {
    if !unsafe { object::nat_rust_value_is_frozen(value) } {
        return Ok(());
    }
    let message = frozen_message(env, value, native_exception)?;
    let keywords = crate::hash_object::create_hash(native_exception)?;
    let key = value::intern_method_name(c"receiver", native_exception)?;
    crate::hash_object::store_entry(env, keywords, key, receiver, native_exception)?;
    let arguments = [message, keywords];
    let source = ArgsSource::tagged(&arguments);
    let frame = unsafe { Args::push(&source, arguments.len(), true, native_exception) }?;
    let class = top_level_constant(env, c"FrozenError", native_exception)?;
    let error = send_frame(env, class, c"new", &frame, native_exception)?;
    unsafe { crate::env::raise_prepared(env, error.to_bits(), native_exception) }?;
    Err(RubyExit::Exception(error.to_bits()))
}

/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_assert_not_frozen_for(
    env: *mut c_void, value: Value, receiver: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_outcome(assert_not_frozen_for(env, value, receiver, native_exception).map(|()| 0), payload) }
}

/// # Safety
///
/// The outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_assert_not_frozen(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(assert_not_frozen(env, value, native_exception).map(|()| 0), payload) }
}

pub fn top_level_constant(env: *mut c_void, name: &CStr, native_exception: *mut c_void) -> RubyResult<Value> {
    let object = unsafe { object::nat_rust_builtin_class(object::BuiltinClass::Object) };
    let found = {
        let _lock = gc::GcLock::new();
        unsafe { constant::own_constant_value(object, name) }
    };
    if !found.is_null() {
        return Ok(Value::from_bits(found as u64));
    }
    let symbol = value::intern_method_name(name, native_exception)?;
    let mut detail = 0;
    let status = unsafe { module_object::nat_rust_module_const_query(env, Value::from_bits(object as u64), symbol, true, false, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

pub(crate) fn read_global(env: *mut c_void, name: &CStr, native_exception: *mut c_void) -> RubyResult<Value> {
    let symbol = value::intern_method_name(name, native_exception)?;
    global_env::read_global_variable(env, symbol, native_exception)
}

pub(crate) fn write_global(env: *mut c_void, name: &CStr, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let symbol = value::intern_method_name(name, native_exception)?;
    global_env::write_global_variable(env, symbol, value, native_exception)
}

pub(crate) fn send_operation(
    env: *mut c_void, left: Value, method: &CStr, right: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    send_with_arguments(env, left, method, &[right], native_exception)
}

pub(crate) fn coerce_operands(
    env: *mut c_void, left: &mut Value, right: &mut Value, native_exception: *mut c_void,
) -> RubyResult<()> {
    let (first, second) = coerce_pair(env, *right, *left, native_exception)?.unwrap_or((*left, *right));
    *left = first;
    *right = second;
    Ok(())
}

pub(crate) fn try_coerce_operands(
    env: *mut c_void, left: &mut Value, right: &mut Value, allow_nil: bool, native_exception: *mut c_void,
) -> RubyResult<bool> {
    if !responds_to(env, *right, c"coerce", native_exception)? {
        return Ok(false);
    }
    let pair = send_with_arguments(env, *right, c"coerce", &[*left], native_exception)?;
    if allow_nil && pair.is_nil() {
        return Ok(false);
    }
    let Some((first, second)) = crate::array_object::pair_elements(pair) else {
        return coerce_type_error(env, native_exception);
    };
    *left = first;
    *right = second;
    Ok(true)
}

// `receiver.coerce(argument)` as a pair, or None when the receiver has no
// coerce method.
fn coerce_pair(env: *mut c_void, receiver: Value, argument: Value, native_exception: *mut c_void) -> RubyResult<Option<(Value, Value)>> {
    if !responds_to(env, receiver, c"coerce", native_exception)? {
        return Ok(None);
    }
    let pair = send_with_arguments(env, receiver, c"coerce", &[argument], native_exception)?;
    match crate::array_object::pair_elements(pair) {
        Some(elements) => Ok(Some(elements)),
        None => coerce_type_error(env, native_exception),
    }
}

fn coerce_type_error<T>(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"coerce must return [x, y]")], native_exception)
}

pub(crate) use crate::complex_object::box_complex;

// The caller supplies a reduced fraction with a positive denominator.
fn box_rational(numerator: Value, denominator: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    crate::rational_object::new_rational(numerator, denominator, native_exception)
}

fn zero_division(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_zero_division(env, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn numeric_double(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<f64> {
    let float = value::coerce_value(env, value, value::ValueConversion::Float, native_exception)?;
    Ok(float_object::float_operand(float).unwrap_or(0.0))
}

pub fn format_start(prefix: &CStr, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_string_create(prefix.as_ptr(), false, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn format_append(output: Value, fragment: Value, suffix: &CStr, native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_string_append_parts(output, core::ptr::null(), fragment, suffix.as_ptr(), native_exception, &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

fn format_fragment(env: *mut c_void, value: Value, inspect: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    if !inspect {
        return coerce_value(env, value, ValueConversion::Stringify, native_exception);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_inspect_fragment(env, value, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

unsafe fn write_outcome(outcome: RubyResult<u64>, payload: *mut u64) -> Status {
    let (status, value) = match outcome {
        Ok(value) => (Status::Ok, value),
        Err(RubyExit::Exception(exception)) => (Status::RubyException, exception),
        Err(RubyExit::Throw(jump)) => (Status::RubyThrow, jump),
        Err(RubyExit::NativeException) => (Status::NativeException, 0),
    };
    unsafe { payload.write(value) };
    status
}

pub unsafe fn write_value_outcome(outcome: RubyResult<Value>, payload: *mut u64) -> Status {
    unsafe { write_outcome(outcome.map(Value::to_bits), payload) }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
enum Comparison {
    Equal,
    Eql,
    Order,
}

#[repr(C)]
pub(crate) struct RecursionFrame {
    left: *mut c_void,
    right: *mut c_void,
    operation: RecursionOperation,
    previous: *const RecursionFrame,
}

#[derive(Clone, Copy, PartialEq)]
enum RecursionOperation {
    Compare(Comparison),
    Hash,
    Inspect,
    Join,
}

struct RecursionScope {
    slot: *mut *const RecursionFrame,
    previous: *const RecursionFrame,
}

impl Drop for RecursionScope {
    fn drop(&mut self) {
        unsafe { self.slot.write(self.previous) };
    }
}

// The slot belongs to the current fiber and contains only frames still on
// its stack. Nested comparisons can read these immutable frames while the
// outer comparison calls back into Ruby.
unsafe fn with_comparison<T>(
    slot: *mut *const RecursionFrame,
    left: *mut c_void,
    right: *mut c_void,
    comparison: Comparison,
    compare: impl FnOnce(bool) -> T,
) -> T {
    unsafe { with_recursion(slot, left, right, RecursionOperation::Compare(comparison), compare) }
}

unsafe fn with_hashing<T>(
    slot: *mut *const RecursionFrame,
    owner: *mut c_void,
    hash: impl FnOnce(bool) -> T,
) -> T {
    unsafe { with_recursion(slot, owner, core::ptr::null_mut(), RecursionOperation::Hash, hash) }
}

unsafe fn with_inspection<T>(
    slot: *mut *const RecursionFrame,
    owner: *mut c_void,
    inspect: impl FnOnce(bool) -> T,
) -> T {
    unsafe { with_recursion(slot, owner, core::ptr::null_mut(), RecursionOperation::Inspect, inspect) }
}

unsafe fn with_joining<T>(
    slot: *mut *const RecursionFrame,
    owner: *mut c_void,
    join: impl FnOnce(bool) -> T,
) -> T {
    unsafe { with_recursion(slot, owner, core::ptr::null_mut(), RecursionOperation::Join, join) }
}

unsafe fn with_recursion<T>(
    slot: *mut *const RecursionFrame,
    left: *mut c_void,
    right: *mut c_void,
    operation: RecursionOperation,
    run: impl FnOnce(bool) -> T,
) -> T {
    let previous = unsafe { slot.read() };
    let mut current = previous;
    while let Some(frame) = unsafe { current.as_ref() } {
        if frame.left == left && frame.right == right && frame.operation == operation {
            return run(true);
        }
        current = frame.previous;
    }

    let frame = RecursionFrame {
        left,
        right,
        operation,
        previous,
    };
    unsafe { slot.write(&frame) };
    let _scope = RecursionScope { slot, previous };
    run(false)
}

const ORDERED_HASH_SEED: i64 = 100019;

fn append_hash(digest: i64, component: i64) -> i64 {
    digest.wrapping_add((digest << 5) ^ component)
}

fn value_hash(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe { nat_rust_value_hash(env, value, native_exception, &mut payload) };
    read_value_outcome(status, payload)
}

fn hash_as_i64(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let mut payload = 0;
    let status = unsafe { nat_rust_hash_as_i64(env, value, native_exception, &mut payload) };
    read_outcome(status, payload).map(|value| value as i64)
}

fn box_hash(digest: i64, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe { nat_rust_box_hash(digest, native_exception, &mut payload) };
    read_value_outcome(status, payload)
}

fn compare_elements(
    env: *mut c_void,
    native_exception: *mut c_void,
    left: Value,
    right: Value,
    comparison: Comparison,
) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe {
        nat_rust_compare_values(env, left, right, comparison, native_exception, &mut payload)
    };
    read_value_outcome(status, payload)
}

// The sign of a <=> result that isn't nil: Integers give their sign, and
// other values are compared with 0.
fn comparison_sign(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    if let Some(number) = value.as_fixnum() {
        return Ok(number.signum());
    }
    bsearch::comparison_sign(env, value, Value::NIL, Value::NIL, native_exception)
}

fn elements_equal(
    env: *mut c_void,
    native_exception: *mut c_void,
    left: Value,
    right: Value,
    comparison: Comparison,
) -> RubyResult<bool> {
    if left.to_bits() == right.to_bits() {
        return Ok(true);
    }
    Ok(compare_elements(env, native_exception, left, right, comparison)?.is_truthy())
}

// Raises "no implicit conversion of X into Y", the message for a value of the
// wrong type where an implicit conversion was expected.
pub fn implicit_conversion_error(env: *mut c_void, value: Value, expected: &CStr, native_exception: *mut c_void) -> RubyResult<Value> {
    let name = if value.is_nil() {
        format_start(c"nil", native_exception)?
    } else {
        let class = send_with_arguments(env, value, c"class", &[], native_exception)?;
        send_with_arguments(env, class, c"inspect", &[], native_exception)?
    };
    let message = format_start(c"no implicit conversion of ", native_exception)?;
    send_with_arguments(env, message, c"<<", &[name], native_exception)?;
    send_with_arguments(env, message, c"<<", &[format_start(c" into ", native_exception)?], native_exception)?;
    send_with_arguments(env, message, c"<<", &[format_start(expected, native_exception)?], native_exception)?;
    let error = top_level_constant(env, c"TypeError", native_exception)?;
    let exception = send_with_arguments(env, error, c"new", &[message], native_exception)?;
    unsafe { env::raise_prepared(env, exception.to_bits(), native_exception) }
}

// The surface Rust extensions (`require 'name.rs'`) compile against through
// `--extern natalie_runtime`.
pub mod ext {
    use core::ffi::{c_char, c_void};

    pub use crate::integer_methods::{box_integer_magnitude, integer_error};
    pub use crate::rust_call::{CallArgs, CallBody};
    pub use crate::string_object::string_from_bytes;
    pub use crate::value::Value;
    pub use crate::{
        format_start, implicit_conversion_error, read_value_outcome, send_with_arguments, top_level_constant,
        write_value_outcome, RubyExit, RubyResult, Status,
    };

    extern "C" {
        fn nat_rust_undump_utf8_encoding() -> *mut c_void;
        fn strlen(text: *const c_char) -> usize;
        #[cfg_attr(target_os = "macos", link_name = "__error")]
        #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
        fn errno_location() -> *mut core::ffi::c_int;
    }

    /// The bytes of a String value, which stay valid until the string changes.
    pub fn string_bytes(string: Value) -> (*const u8, usize) {
        let pointer = string.to_bits() as *mut c_void;
        unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
    }

    /// A new UTF-8 String copied from a NUL-terminated C string.
    pub fn string_from_c_str(text: *const c_char, native_exception: *mut c_void) -> RubyResult<Value> {
        let length = if text.is_null() { 0 } else { unsafe { strlen(text) } };
        let bytes = if text.is_null() { b"".as_ptr() } else { text.cast::<u8>() };
        string_from_bytes(bytes, length, unsafe { nat_rust_undump_utf8_encoding() }, native_exception)
    }

    /// Converts a value with Ruby's implicit Integer conversion (`to_int`),
    /// raising TypeError or RangeError like a native integer argument.
    pub fn integer_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
        let integer = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer, native_exception)?;
        match integer.as_fixnum() {
            Some(number) => Ok(number),
            None => integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", native_exception),
        }
    }

    /// Converts an argument to a String with `to_str`, raising TypeError when
    /// it can't be.
    pub fn string_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        crate::value::coerce_value(env, value, crate::value::ValueConversion::String, native_exception)
    }

    /// Raises the SystemCallError for the current `errno`.
    pub fn raise_errno<T>(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
        let mut detail = 0;
        let status = unsafe { crate::errors::nat_rust_env_errno(env, native_exception, &mut detail) };
        read_value_outcome(status, detail)?;
        integer_error(env, c"SystemCallError", c"unknown error", native_exception)
    }

    /// The calling thread's current `errno`.
    pub fn last_errno() -> core::ffi::c_int {
        unsafe { *errno_location() }
    }

    /// Raises the SystemCallError for an errno value.
    pub fn raise_errno_code<T>(env: *mut c_void, code: core::ffi::c_int, native_exception: *mut c_void) -> RubyResult<T> {
        let mut detail = 0;
        let status = unsafe { crate::errors::nat_rust_raise_errno_code(env, code, native_exception, &mut detail) };
        read_value_outcome(status, detail)?;
        integer_error(env, c"SystemCallError", c"unknown error", native_exception)
    }

    /// Raises a new instance of `class` with `message`.
    pub fn raise_message<T>(env: *mut c_void, class: Value, message: Value, native_exception: *mut c_void) -> RubyResult<T> {
        let exception = send_with_arguments(env, class, c"new", &[message], native_exception)?;
        unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }?;
        Err(RubyExit::Exception(exception.to_bits()))
    }

    /// A new binary (ASCII-8BIT) String holding a copy of the bytes.
    pub fn binary_string(bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
        let bytes = if bytes.is_null() { b"".as_ptr() } else { bytes };
        string_from_bytes(bytes, length, unsafe { crate::string_object::nat_rust_binary_encoding() }, native_exception)
    }

    /// Makes instances of `klass` (and its subclasses) native data objects,
    /// which hold a pointer set with `set_native_data`. Call it before the
    /// class has subclasses or instances.
    pub fn native_data_class(env: *mut c_void, klass: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        const OBJECT: core::ffi::c_int = 26;
        if unsafe { crate::object::nat_rust_value_type(klass) } != crate::object::CLASS {
            let class = crate::object::real_class(klass);
            return crate::errors::raise(
                env, c"TypeError", &[crate::errors::Part::Display(class), crate::errors::Part::Text(b" can't be coerced into Class")], native_exception,
            );
        }
        let slot = unsafe { crate::class_object::object_type_slot(klass) };
        let object_type = unsafe { slot.read() };
        if object_type != OBJECT && object_type != crate::void_p_object::VOID_P {
            return crate::errors::raise(
                env, c"TypeError", &[crate::errors::Part::Display(klass), crate::errors::Part::Text(b" already has a native object type")], native_exception,
            );
        }
        unsafe { slot.write(crate::void_p_object::VOID_P) };
        Ok(klass)
    }

    /// The pointer held by a native data object, or null for any other value.
    pub fn native_data(object: Value) -> *mut c_void {
        crate::void_p_object::nat_rust_native_data(object)
    }

    /// Stores a pointer in a native data object. When the object is
    /// collected, `cleanup` (if given) runs with the pointer, unless it was
    /// set back to null. Returns false when `object` isn't native data.
    pub fn set_native_data(object: Value, pointer: *mut c_void, cleanup: Option<unsafe extern "C" fn(*mut c_void)>) -> bool {
        crate::void_p_object::nat_rust_set_native_data(object, pointer, cleanup)
    }

    /// The length of an Array, or None for any other value.
    pub fn array_length(array: Value) -> Option<usize> {
        crate::array_object::ArrayHandle::from_value(array).map(|array| array.len())
    }

    /// The element of an Array at `index`, or None when it's out of range or
    /// `array` isn't an Array.
    pub fn array_get(array: Value, index: usize) -> Option<Value> {
        crate::array_object::ArrayHandle::from_value(array)?.get(index)
    }

    /// A new String in the default (UTF-8) encoding holding a copy of the bytes.
    pub fn utf8_string(bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
        let bytes = if bytes.is_null() { b"".as_ptr() } else { bytes };
        string_from_bytes(bytes, length, unsafe { nat_rust_undump_utf8_encoding() }, native_exception)
    }

    /// Converts a value with Ruby's implicit Integer conversion to its
    /// magnitude and sign, raising RangeError when the magnitude needs more
    /// than 64 bits.
    pub fn integer_magnitude(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<(u64, bool)> {
        let integer = crate::value::coerce_value(env, value, crate::value::ValueConversion::Integer, native_exception)?;
        if let Some(number) = integer.as_fixnum() {
            return Ok((number.unsigned_abs(), number < 0));
        }
        let bits = crate::integer_methods::magnitude_bits(integer);
        if bits > 64 {
            return integer_error(env, c"RangeError", c"bignum too big to convert into 'unsigned long long'", native_exception);
        }
        let mut magnitude: u64 = 0;
        let mut index = bits;
        while index > 0 {
            index = index.wrapping_sub(1);
            magnitude = magnitude.wrapping_mul(2) | crate::integer_methods::magnitude_bit(integer, index) as u64;
        }
        let negative = crate::integer_methods::compare_integers(integer, Value::from_fixnum(0)) == core::cmp::Ordering::Less;
        Ok((magnitude, negative))
    }

    /// The value of a Float, or None for any other value.
    pub fn float_value(value: Value) -> Option<f64> {
        crate::float_object::float_operand(value)
    }

    /// A new Float.
    pub fn new_float(number: f64, native_exception: *mut c_void) -> RubyResult<Value> {
        crate::float_object::box_float(number, native_exception)
    }

    /// A new Array holding the given values.
    /// Sends `method` (a Symbol) to `receiver` with `arguments`, an optional
    /// keyword Hash, and an optional Proc as the block. `public_only`
    /// rejects private and protected methods, as `public_send` does. A
    /// `throw` or exception that escapes comes back as `Err`.
    #[allow(clippy::too_many_arguments)]
    pub fn checked_send(
        env: *mut c_void, receiver: Value, method: Value, arguments: &[Value], keywords: Option<Value>, block: Value, public_only: bool,
        native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        let list = new_array(arguments, native_exception)?;
        if let Some(hash) = keywords {
            send_with_arguments(env, list, c"push", &[hash], native_exception)?;
        }
        let count = arguments.len().wrapping_add(usize::from(keywords.is_some()));
        let source = crate::args::ArgsSource::array(list);
        let frame = unsafe { crate::args::Args::push(&source, count, keywords.is_some(), native_exception) }?;
        let block = if block.is_nil() { core::ptr::null_mut() } else { unsafe { crate::proc_object::nat_rust_proc_block(block) } };
        unsafe { crate::value::forward_send(env, receiver, method.to_bits() as *mut c_void, &frame, block, public_only, native_exception) }
    }

    /// The value a `throw` exit carries, or nil.
    pub fn thrown_value(jump: u64) -> Value {
        let mut value = Value::NIL;
        unsafe { crate::throw_catch_exception::nat_rust_throw_data_value((jump as *const u8).wrapping_add(8).cast(), &mut value) };
        value
    }

    pub fn new_array(values: &[Value], native_exception: *mut c_void) -> RubyResult<Value> {
        let (handle, array) = crate::array_object::ArrayHandle::create(values.len(), native_exception)?;
        let _lock = crate::gc::GcLock::new();
        let mut index = 0;
        while let Some(&value) = values.get(index) {
            unsafe { handle.push_locked(value) };
            index = index.wrapping_add(1);
        }
        Ok(array)
    }
}

pub(crate) unsafe fn nat_rust_zero_division(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome: RubyResult<u64> = errors::raise(env, c"ZeroDivisionError", &[errors::Part::Text(b"divided by 0")], native_exception);
    unsafe { write_outcome(outcome, payload) }
}

// A String of NUL-terminated text, US-ASCII or UTF-8.
pub(crate) unsafe fn nat_rust_string_create(text: *const c_char, ascii: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let encoding = if ascii { unsafe { string_object::nat_rust_ascii_encoding() } } else { string_object::utf8_encoding() };
    let outcome = string_object::string_from_bytes(text.cast(), unsafe { strlen(text) }, encoding, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

// Appends an optional prefix, a String (or nothing for nil), and an optional
// suffix.
pub(crate) unsafe fn nat_rust_string_append_parts(
    output: Value, prefix: *const c_char, fragment: Value, suffix: *const c_char, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    extern "C" {
        fn strlen(text: *const c_char) -> usize;
    }
    let string = output.to_bits() as *mut c_void;
    let outcome = (|| {
        if !prefix.is_null() {
            string_object::append_bytes(string, prefix.cast(), unsafe { strlen(prefix) }, native_exception)?;
        }
        if !fragment.is_nil() {
            let part = fragment.to_bits() as *mut c_void;
            unsafe { string_object::append_bytes(string, string_object::string_bytes_address(part), string_object::string_length_at(part), native_exception)? };
        }
        if !suffix.is_null() {
            string_object::append_bytes(string, suffix.cast(), unsafe { strlen(suffix) }, native_exception)?;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

pub(crate) unsafe fn nat_rust_inspect_fragment(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(send_with_arguments(env, value, c"inspect", &[], native_exception), payload) }
}

pub(crate) unsafe fn nat_rust_value_hash(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(send_with_arguments(env, value, c"hash", &[], native_exception), payload) }
}

pub(crate) unsafe fn nat_rust_hash_as_i64(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(integer_methods::integer_to_i64(env, value, native_exception).map(|number| number as u64), payload) }
}

pub(crate) unsafe fn nat_rust_box_hash(digest: i64, _native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { payload.write(bignum::Owned::from_i64(digest).into_value().to_bits()) };
    Status::Ok
}

pub(crate) unsafe fn nat_rust_append_symbol(array: *mut c_void, name: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut detail = 0;
    let status = unsafe { array_object::nat_rust_collect_array_element(Value::from_bits(array as u64), Value::from_bits(name as u64), native_exception, &mut detail) };
    unsafe { payload.write(detail) };
    status
}

pub(crate) unsafe fn nat_rust_compare_values(
    env: *mut c_void, left: Value, right: Value, comparison: Comparison, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let method = match comparison {
        Comparison::Equal => c"==",
        Comparison::Eql => c"eql?",
        Comparison::Order => c"<=>",
    };
    unsafe { write_value_outcome(send_with_arguments(env, left, method, &[right], native_exception), payload) }
}

pub(crate) unsafe fn nat_rust_warn_block_overrides_default(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn nat_rust_env_warn_message(env: *mut c_void, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    }
    let outcome = format_start(c"block supersedes default value argument", native_exception).and_then(|message| {
        let mut detail = 0;
        let status = unsafe { nat_rust_env_warn_message(env, message, native_exception, &mut detail) };
        read_outcome(status, detail).map(|_| 0)
    });
    unsafe { write_outcome(outcome, payload) }
}

/// Yields the `count` arguments starting at `start` on the argument stack
/// to `block`.
///
/// # Safety
///
/// The frame must be live on the current fiber, and `block` and the output
/// slots valid.
pub(crate) unsafe fn nat_rust_yield(
    env: *mut c_void, block: *mut c_void, start: usize, count: usize, receiver: Value, has_receiver: bool, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut args = crate::args::NativeArgs::borrowed(start, count, false);
    unsafe {
        crate::block::nat_rust_run_block_checked(block, env, core::ptr::addr_of_mut!(args).cast(), core::ptr::null_mut(), receiver, has_receiver, native_exception, payload)
    }
}

/// Runs `block` with a native `Args` frame and `receiver` as self.
///
/// # Safety
///
/// `args`, `block`, and the output slots must be valid.
pub(crate) unsafe fn nat_rust_run_block_with_args(
    env: *mut c_void, receiver: Value, args: *mut c_void, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::block::nat_rust_run_block_checked(block, env, args, core::ptr::null_mut(), receiver, true, native_exception, payload) }
}
