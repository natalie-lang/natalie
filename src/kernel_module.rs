use crate::{
    args::{nat_rust_argument_value, Args, ArgsSource}, array_object::{singleton_array, ArrayHandle}, box_complex, box_rational,
    complex_object::complex_parts,
    float_object::{box_float, float_operand, float_to_integer, float_to_rational},
    integer_methods::{integer_float, integer_ratio_to_float, is_integer},
    rational_object::{divide_rational_parts, integer_or_rational_parts, rational_parts},
    assert_not_frozen, read_global, responds_to, send_frame, send_operation, send_with_arguments, send_without_arguments, top_level_constant,
    string_object::{parse_complex, parse_float, parse_integer, parse_rational},
    env::{caller_environment, current_exception, has_catch, raise_prepared},
    module_object::{define_copied_method, define_method_name, nat_rust_read_method_body, MethodBodyKind},
    hash_object::create_hash,
    object::{dispatch_class, nat_rust_value_class, nat_rust_value_type, singleton_class, ARRAY, HASH, MODULE, STRING},
    value::{call_optional_conversion, call_respond_hook, coerce_value, conversion_error, ValueConversion, forward_send, intern_method_name, probe_method, ConversionError},
    read_outcome, read_value_outcome, throw_catch_exception, write_value_outcome, Block, RubyExit,
    RubyResult, Status, Value,
};
use core::{ffi::{c_int, c_void, CStr}, ptr};


/// # Safety
///
/// The environment, receiver, name, and any supplied source or block must
/// remain live across callbacks. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_singleton_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    source: Value,
    has_source: bool,
    block: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let (body, copied) = if has_source {
            let mut body = ptr::null_mut();
            match unsafe { nat_rust_read_method_body(source, &mut body) } {
                MethodBodyKind::Proc => (body, false),
                MethodBodyKind::Method => (body, true),
                MethodBodyKind::Invalid => {
                    let status = unsafe {
                        singleton_method_body_error(
                            env, source, true, &mut result,
                        )
                    };
                    return read_value_outcome(status, result);
                }
            }
        } else if block.is_null() {
            let status = unsafe {
                singleton_method_body_error(
                    env, source, false, &mut result,
                )
            };
            return read_value_outcome(status, result);
        } else {
            (block, false)
        };

        let name = unsafe { define_method_name(env, name) }?;
        if copied {
            let singleton = unsafe { singleton_class(env, receiver) }?;
            return unsafe {
                define_copied_method(
                    env, singleton, name.to_bits() as *mut c_void, body,
                )
            };
        }
        let singleton = unsafe { singleton_class(env, receiver) }?;
        if unsafe { crate::object::nat_rust_value_is_frozen(singleton) } {
            return crate::errors::raise(
                env, c"FrozenError", &[crate::errors::Part::Text(b"can't modify frozen object: "), crate::errors::Part::Display(receiver)],
            );
        }
        let status = unsafe {
            crate::module_object::nat_rust_define_block_body(env, singleton, name.to_bits() as *mut c_void, body, &mut result)
        };
        read_value_outcome(status, result)?;
        Ok(name)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, receiver and name must stay live across callbacks.
/// The native exception slot must be valid.
pub(crate) unsafe fn respond_to_method(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    include_all: bool,
    ) -> RubyResult<bool> {
    const PUBLIC: core::ffi::c_int = 2;
    let symbol = unsafe { define_method_name(env, name) }?;
    let klass = unsafe { dispatch_class(receiver) };
    let found = unsafe { probe_method(env, klass, symbol.to_bits() as *mut c_void) }?;
    if !found.method.is_null() && (found.visibility == PUBLIC || include_all) {
        return Ok(true);
    }
    let hook = intern_method_name(c"respond_to_missing?")?;
    let handler = unsafe { probe_method(env, klass, hook.to_bits() as *mut c_void) }?;
    if handler.method.is_null() {
        return Ok(false);
    }
    unsafe { call_respond_hook(env, receiver, hook, symbol, include_all) }
}

/// # Safety
///
/// The environment, receiver and name must stay live across callbacks.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_respond_to(
    env: *mut c_void,
    receiver: Value,
    name: Value,
    include_all: bool,
    payload: *mut u64,
) -> Status {
    let result = unsafe { respond_to_method(env, receiver, name, include_all) };
    unsafe { write_value_outcome(result.map(Value::from_bool), payload) }
}

/// # Safety
///
/// The environment, receiver, argument frame and any block must stay
/// live across callbacks. Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_dynamic_send(
    env: *mut c_void,
    receiver: Value,
    args: *mut c_void,
    block: *mut c_void,
    public_only: bool,
    payload: *mut u64,
) -> Status {
    let status = unsafe { nat_rust_take_send_name(env, args, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let name = unsafe { *payload } as *mut c_void;
    let outcome = (|| {
        let frame = unsafe { Args::copy_window(args, None) }?;
        let caller = unsafe { caller_environment(env) };
        unsafe { forward_send(caller, receiver, name, &frame, block, public_only) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and argument frame must remain live across callbacks.
/// The native exception and result slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_raise(
    env: *mut c_void,
    args: *mut c_void,
    payload: *mut u64,
) -> Status {
    let current = unsafe { current_exception(env) };
    let mut result = 0;
    let outcome = (|| {
        let status = unsafe {
            nat_rust_create_exception_for_raise(env, args, current, &mut result)
        };
        let exception = read_outcome(status, result)?;
        unsafe { raise_prepared(env, exception) }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn run_catch(block: &mut Block, tag: Value) -> RubyResult<Value> {
    let result = block.run(&[tag]);
    let Err(RubyExit::Throw(jump)) = result else {
        return result;
    };
    unsafe { throw_catch_exception::matching_value(jump, tag) }?
        .ok_or(RubyExit::Throw(jump))
}

crate::rust_method::rust_method!(nat_rust_kernel_catch, |env, _, args, _, block| {
    if block.is_null() {
        return crate::errors::raise(env, c"LocalJumpError", &[crate::errors::Part::Text(b"no block given")]);
    }
    let tag = if args.len() > 0 {
        args.get(0)
    } else {
        let object = crate::top_level_constant(env, c"Object")?;
        crate::send_with_arguments(env, object, c"new", &[])?
    };
    let mut frame = crate::env::StackEnv::catch_frame(env, tag);
    let mut block = unsafe { Block::new(frame.as_env(), block) };
    run_catch(&mut block, tag)
});

unsafe fn throw(
    env: *mut c_void,
    tag: Value,
    value: Value,
    ) -> RubyResult<Value> {
    if unsafe { has_catch(env, tag) }? {
        Err(unsafe { throw_catch_exception::new_exit(tag, value) }?)
    } else {
        let message = crate::errors::message(env, &[crate::errors::Part::Text(b"uncaught throw "), crate::errors::Part::Inspect(tag)])?;
        let class = crate::top_level_constant(env, c"UncaughtThrowError")?;
        let exception = send_with_arguments(env, class, c"new", &[tag, value, message])?;
        unsafe { raise_prepared(env, exception.to_bits()) }
    }
}

/// # Safety
///
/// The caller supplies a live environment and tagged values, initialized
/// native exception storage, and a writable outcome slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_throw(
    env: *mut c_void,
    tag: Value,
    value: Value,
    payload: *mut u64,
) -> Status {
    let result = unsafe { throw(env, tag, value) };
    unsafe { write_value_outcome(result, payload) }
}

fn run_loop(block: &mut Block) -> RubyResult<Value> {
    // Each pass is an interrupt checkpoint, as in a `while` loop, so
    // Thread#kill and Thread#raise reach a thread spinning in `loop`.
    let checkpoint = |env: *mut c_void| {
        let mut payload = 0;
        let status = unsafe { crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::NonBlocking, &mut payload) };
        crate::read_outcome(status, payload).map(|_| ())
    };
    loop {
        let exit = match checkpoint(block.env).and_then(|_| block.run(&[])) {
            Ok(_) => continue,
            Err(exit) => exit,
        };
        let exception = match exit {
            RubyExit::Exception(exception) => exception,
            _ => return Err(exit),
        };

        let stop_iteration = crate::top_level_constant(block.env, c"StopIteration")?;
        if !unsafe { crate::object::nat_rust_value_is_a(Value::from_bits(exception), stop_iteration) } {
            return Err(exit);
        }
        crate::global_env::set_rescued(true);
        return send_with_arguments(block.env, Value::from_bits(exception), c"result", &[]);
    }
}

/// # Safety
///
/// The runtime must provide a live environment and receiver, a live block
/// when present, and valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_loop(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    payload: *mut u64,
) -> Status {
    if block.is_null() {
        let outcome = crate::block::sized_enumerator(env, receiver, c"loop", &[], Some(infinite_size_block), Value::NIL);
        return unsafe { crate::write_value_outcome(outcome, payload) };
    }
    let mut block = unsafe { Block::new(env, block) };
    unsafe { write_value_outcome(run_loop(&mut block), payload) }
}

fn tap(block: &mut Block, receiver: Value) -> RubyResult<Value> {
    block.run(&[receiver])?;
    Ok(receiver)
}

/// # Safety
///
/// The runtime must provide a live environment and receiver, a live block
/// when present, and valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_tap(
    env: *mut c_void,
    receiver: Value,
    block: *mut c_void,
    payload: *mut u64,
) -> Status {
    if block.is_null() {
        return unsafe { tap_missing_block(env, payload) };
    }
    let mut block = unsafe { Block::new(env, block) };
    unsafe { write_value_outcome(tap(&mut block, receiver), payload) }
}


// Keep these tags in sync with kernel_module.cpp.
enum ComplexConversionError {
    NilArgument,
    NonReal,
    NoConversion,
    InvalidConversion,
}

fn complex_conversion_error(
    env: *mut c_void, error: ComplexConversionError, input: Value, converted: Value, ) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { complex_conversion_error_status(env, error, input, converted, &mut detail) };
    read_value_outcome(status, detail)
}

fn builtin_real(value: Value) -> bool {
    is_integer(value) || float_operand(value).is_some() || rational_parts(value).is_some()
}

fn numeric_argument(env: *mut c_void, value: Value) -> RubyResult<bool> {
    if builtin_real(value) || complex_parts(value).is_some() {
        return Ok(true);
    }
    if !responds_to(env, value, c"real?")? {
        return Ok(false);
    }
    let numeric = crate::top_level_constant(env, c"Numeric")?;
    Ok(unsafe { crate::object::nat_rust_value_is_a(value, numeric) })
}

fn real_argument(env: *mut c_void, value: Value) -> RubyResult<bool> {
    if builtin_real(value) {
        return Ok(true);
    }
    if complex_parts(value).is_some() {
        return Ok(false);
    }
    Ok(send_without_arguments(env, value, c"real?")?.is_truthy())
}

fn parse_complex_argument(env: *mut c_void, value: Value, raise: bool) -> RubyResult<Value> {
    if !unsafe { crate::object::is_string(value) } {
        return Ok(value);
    }
    parse_complex(env, value, true, raise)
}

fn numeric_zero(env: *mut c_void, value: Value) -> RubyResult<bool> {
    if is_integer(value) {
        return Ok(value.as_fixnum() == Some(0));
    }
    if let Some(number) = float_operand(value) {
        return Ok(number == 0.0);
    }
    if let Some((numerator, _)) = rational_parts(value) {
        return Ok(numerator.as_fixnum() == Some(0));
    }
    let zero = Value::from_fixnum(0);
    Ok(send_operation(env, value, c"==", zero)?.is_truthy())
}

fn exact_zero(env: *mut c_void, value: Value) -> RubyResult<bool> {
    Ok(float_operand(value).is_none() && numeric_zero(env, value)?)
}

fn unwrap_exact_real(env: *mut c_void, value: Value) -> RubyResult<Value> {
    if let Some((real, imaginary)) = complex_parts(value) {
        if exact_zero(env, imaginary)? {
            return Ok(real);
        }
    }
    Ok(value)
}

fn convert_to_complex(env: *mut c_void, input: Value, raise: bool) -> RubyResult<Value> {
    if responds_to(env, input, c"to_c")? {
        match send_without_arguments(env, input, c"to_c") {
            Ok(value) if complex_parts(value).is_some() => return Ok(value),
            Ok(value) if raise => {
                return complex_conversion_error(env, ComplexConversionError::InvalidConversion, input, value);
            }
            Err(error) if raise => return Err(error),
            _ => return Ok(Value::NIL),
        }
    }
    if raise {
        return complex_conversion_error(env, ComplexConversionError::NoConversion, input, Value::NIL);
    }
    Ok(Value::NIL)
}

fn kernel_complex(
    env: *mut c_void, real: Value, imaginary: Option<Value>, raise: bool, ) -> RubyResult<Value> {
    if real.is_nil() || imaginary.is_some_and(Value::is_nil) {
        return if raise {
            complex_conversion_error(env, ComplexConversionError::NilArgument, Value::NIL, Value::NIL)
        } else {
            Ok(Value::NIL)
        };
    }
    let mut real = parse_complex_argument(env, real, raise)?;
    if real.is_nil() {
        return Ok(Value::NIL);
    }
    let Some(imaginary) = imaginary else {
        if !numeric_argument(env, real)? {
            return convert_to_complex(env, real, raise);
        }
        if !real_argument(env, real)? {
            return Ok(real);
        }
        return box_complex(real, Value::from_fixnum(0));
    };
    let mut imaginary = parse_complex_argument(env, imaginary, raise)?;
    if imaginary.is_nil() {
        return Ok(Value::NIL);
    }
    real = unwrap_exact_real(env, real)?;
    imaginary = unwrap_exact_real(env, imaginary)?;
    let real_numeric = numeric_argument(env, real)?;
    let imaginary_numeric = numeric_argument(env, imaginary)?;
    if !real_numeric || !imaginary_numeric {
        return if raise || (!real_numeric && imaginary_numeric && real_argument(env, imaginary)?) {
            complex_conversion_error(env, ComplexConversionError::NonReal, Value::NIL, Value::NIL)
        } else {
            Ok(Value::NIL)
        };
    }

    match (complex_parts(real), complex_parts(imaginary)) {
        (Some((inner_real, inner_imaginary)), None) => {
            if exact_zero(env, imaginary)? {
                return Ok(real);
            }
            if numeric_zero(env, inner_imaginary)? {
                real = inner_real;
            }
        }
        (None, Some((inner_real, inner_imaginary))) if numeric_zero(env, inner_imaginary)? => {
            if !raise {
                return Ok(Value::NIL);
            }
            imaginary = inner_real;
        }
        (Some((first_real, first_imaginary)), Some((second_real, second_imaginary)))
            if numeric_zero(env, first_imaginary)?
                && numeric_zero(env, second_imaginary)? =>
        {
            if !raise {
                return Ok(Value::NIL);
            }
            real = first_real;
            imaginary = second_real;
        }
        _ => {}
    }

    if real_argument(env, real)? && real_argument(env, imaginary)? {
        return box_complex(real, imaginary);
    }
    let i = box_complex(Value::from_fixnum(0), Value::from_fixnum(1))?;
    let rotated = send_operation(env, imaginary, c"*", i)?;
    send_operation(env, real, c"+", rotated)
}

/// # Safety
/// The environment and supplied values must be live through Ruby calls,
/// and both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_complex(
    env: *mut c_void, real: Value, imaginary: Value, has_imaginary: bool, raise: bool,
    payload: *mut u64,
) -> Status {
    let imaginary = has_imaginary.then_some(imaginary);
    unsafe { write_value_outcome(kernel_complex(env, real, imaginary, raise), payload) }
}

// Keep these tags in sync with kernel_module.cpp.
enum RationalConversionError {
    NilArgument,
    NotInteger,
    NoConversion,
    InvalidConversion,
}

fn rational_conversion_error(
    env: *mut c_void, error: RationalConversionError, input: Value, converted: Value,
    raise: bool, ) -> RubyResult<Value> {
    if !raise {
        return Ok(Value::NIL);
    }
    let mut detail = 0;
    let status = unsafe { rational_conversion_error_status(env, error, input, converted, &mut detail) };
    read_value_outcome(status, detail)
}

#[derive(Clone, Copy)]
enum RationalArgument {
    Single,
    Numerator,
    Denominator,
}

fn rational_operand(
    env: *mut c_void, input: Value, argument: RationalArgument, raise: bool, ) -> RubyResult<Value> {
    let input = unwrap_exact_real(env, input)?;
    if integer_or_rational_parts(input).is_some() {
        return Ok(input);
    }
    if let Some(number) = float_operand(input) {
        return float_to_rational(env, number);
    }
    if unsafe { crate::object::is_string(input) } {
        return parse_rational(env, input, raise);
    }
    if matches!(argument, RationalArgument::Denominator) && numeric_argument(env, input)? {
        return Ok(input);
    }
    if matches!(argument, RationalArgument::Numerator) {
        if let Some((_, imaginary)) = complex_parts(input) {
            if !numeric_zero(env, imaginary)? {
                return Ok(input);
            }
        }
    }

    let failure = if matches!(argument, RationalArgument::Single) {
        RationalConversionError::NoConversion
    } else {
        RationalConversionError::NotInteger
    };
    if responds_to(env, input, c"to_r")? {
        return match send_without_arguments(env, input, c"to_r") {
            Ok(number) if rational_parts(number).is_some() => Ok(number),
            Ok(number) => {
                let error = if number.is_nil() && !matches!(argument, RationalArgument::Single) {
                    failure
                } else {
                    RationalConversionError::InvalidConversion
                };
                rational_conversion_error(env, error, input, number, raise)
            }
            Err(error) if raise => Err(error),
            Err(_) => Ok(Value::NIL),
        };
    }
    if !matches!(argument, RationalArgument::Single) && numeric_argument(env, input)? {
        return Ok(input);
    }
    if responds_to(env, input, c"to_int")? {
        match send_without_arguments(env, input, c"to_int") {
            Ok(number) if is_integer(number) => return Ok(number),
            _ => {}
        }
    }
    rational_conversion_error(env, failure, input, Value::NIL, raise)
}

pub(crate) fn kernel_rational(
    env: *mut c_void, numerator: Value, denominator: Option<Value>, raise: bool, ) -> RubyResult<Value> {
    if numerator.is_nil() || denominator.is_some_and(Value::is_nil) {
        return rational_conversion_error(env, RationalConversionError::NilArgument, Value::NIL, Value::NIL, raise);
    }
    let argument = if denominator.is_some() { RationalArgument::Numerator } else { RationalArgument::Single };
    let numerator = rational_operand(env, numerator, argument, raise)?;
    if numerator.is_nil() {
        return Ok(numerator);
    }
    let one = Value::from_fixnum(1);
    let Some(denominator) = denominator else {
        return if is_integer(numerator) {
            box_rational(numerator, one)
        } else {
            Ok(numerator)
        };
    };
    let denominator = rational_operand(env, denominator, RationalArgument::Denominator, raise)?;
    if denominator.is_nil() {
        return Ok(denominator);
    }

    if let (Some(left), Some(right)) = (integer_or_rational_parts(numerator), integer_or_rational_parts(denominator)) {
        if !is_integer(numerator) && right.0.as_fixnum() == Some(1) && right.1.as_fixnum() == Some(1) {
            return Ok(numerator);
        }
        return divide_rational_parts(env, left, right);
    }
    let numerator = if is_integer(numerator) {
        box_rational(numerator, one)?
    } else {
        numerator
    };
    send_operation(env, numerator, c"/", denominator)
}

/// # Safety
/// The environment and supplied values must stay live through Ruby calls,
/// and both writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_rational(
    env: *mut c_void, numerator: Value, denominator: Value, has_denominator: bool, raise: bool,
    payload: *mut u64,
) -> Status {
    let denominator = has_denominator.then_some(denominator);
    unsafe { write_value_outcome(kernel_rational(env, numerator, denominator, raise), payload) }
}

pub(crate) fn kernel_float(
    env: *mut c_void, input: Value, raise: bool, ) -> RubyResult<Value> {
    if float_operand(input).is_some() {
        return Ok(input);
    }
    if let Some(number) = integer_float(input) {
        return box_float(number);
    }
    if let Some((numerator, denominator)) = rational_parts(input) {
        let number = integer_ratio_to_float(env, numerator, denominator, 0)?;
        return box_float(number);
    }
    if unsafe { crate::object::is_string(input) } {
        return parse_float(env, input, true, raise);
    }

    let converted = (|| {
        if input.is_nil() || !responds_to(env, input, c"to_f")? {
            return Ok(None);
        }
        send_without_arguments(env, input, c"to_f").map(Some)
    })();
    match converted {
        Ok(Some(value)) if float_operand(value).is_some() => Ok(value),
        Ok(result) if raise => {
            let mut detail = 0;
            let status = unsafe {
                float_conversion_error(
                    env, input, result.unwrap_or(Value::NIL), result.is_some(), &mut detail,
                )
            };
            read_value_outcome(status, detail)
        }
        Err(error) if raise => Err(error),
        _ => Ok(Value::NIL),
    }
}

/// # Safety
/// The environment and input must stay live through Ruby conversion.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_float(
    env: *mut c_void, input: Value, raise: bool, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(kernel_float(env, input, raise), payload) }
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
enum IntegerConversionError {
    BaseForNonString,
    InvalidBase,
    InvalidBaseResult,
    FloatBaseRange,
    NoConversion,
    InvalidConversion,
}

fn integer_conversion_error<T>(
    env: *mut c_void, error: IntegerConversionError, input: Value, converted: Value, ) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    match error {
        IntegerConversionError::BaseForNonString => raise(env, c"ArgumentError", &[Part::Text(b"base specified for non string value")]),
        IntegerConversionError::InvalidBase if input.is_nil() => {
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion from nil to integer")])
        }
        IntegerConversionError::InvalidBase => {
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::Describe(input), Part::Text(b" into Integer")])
        }
        IntegerConversionError::InvalidBaseResult => raise(
            env, c"TypeError",
            &[Part::Text(b"can't convert "), Part::ClassOf(input), Part::Text(b" to Integer ("), Part::ClassOf(input), Part::Text(b"#to_int gives "), Part::ClassOf(converted), Part::Text(b")")],
        ),
        IntegerConversionError::FloatBaseRange => {
            extern "C" {
                fn snprintf(buffer: *mut core::ffi::c_char, size: usize, format: *const core::ffi::c_char, ...) -> c_int;
            }
            let number = float_operand(input).unwrap_or(0.0);
            if number.is_nan() {
                return raise(env, c"RangeError", &[Part::Text(b"float NaN out of range of integer")]);
            }
            if number.is_infinite() {
                let text: &[u8] = if number < 0.0 { b"float -Inf out of range of integer" } else { b"float Inf out of range of integer" };
                return raise(env, c"RangeError", &[Part::Text(text)]);
            }
            let mut text = [0u8; 40];
            let length = unsafe { snprintf(text.as_mut_ptr().cast(), text.len(), c"%.10g".as_ptr(), number) };
            let length = (length.max(0) as usize).min(text.len().wrapping_sub(1));
            raise(env, c"RangeError", &[Part::Text(b"float "), Part::Bytes(text.as_ptr(), length), Part::Text(b" out of range of integer")])
        }
        IntegerConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Integer")])
        }
        IntegerConversionError::InvalidConversion => raise(
            env, c"TypeError",
            &[Part::Text(b"can't convert "), Part::ClassOf(input), Part::Text(b" to Integer ("), Part::ClassOf(input), Part::Text(b"#to_i gives "), Part::ClassOf(converted), Part::Text(b")")],
        ),
    }
}

fn integer_radix(env: *mut c_void, input: Value) -> RubyResult<c_int> {
    let base = if is_integer(input) {
        input
    } else if let Some(number) = float_operand(input) {
        // Radix coercion first narrows a Float to a signed machine integer.
        const BOUND: f64 = (1u64 << 63) as f64;
        if !(-BOUND..BOUND).contains(&number) {
            return integer_conversion_error(env, IntegerConversionError::FloatBaseRange, input, Value::NIL);
        }
        float_to_integer(env, number)?
    } else {
        if !responds_to(env, input, c"to_int")? {
            return integer_conversion_error(env, IntegerConversionError::InvalidBase, input, Value::NIL);
        }
        let base = send_without_arguments(env, input, c"to_int")?;
        if !is_integer(base) {
            return integer_conversion_error(env, IntegerConversionError::InvalidBaseResult, input, base);
        }
        base
    };
    if let Some(base) = base.as_fixnum().and_then(|base| c_int::try_from(base).ok()) {
        return Ok(base);
    }
    let number = crate::integer_methods::integer_to_i64(env, base)?;
    match c_int::try_from(number) {
        Ok(number) => Ok(number),
        Err(_) => crate::errors::raise(
            env, c"RangeError",
            &[crate::errors::Part::Text(b"integer "), crate::errors::Part::Integer(number), crate::errors::Part::Text(if number < 0 { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" })],
        ),
    }
}

fn convert_to_integer(env: *mut c_void, input: Value, raise: bool) -> RubyResult<Value> {
    if !input.is_nil() && responds_to(env, input, c"to_int")? {
        match send_without_arguments(env, input, c"to_int") {
            Ok(value) if is_integer(value) => return Ok(value),
            _ => {}
        }
    }

    let result = (|| {
        if input.is_nil() || !responds_to(env, input, c"to_i")? {
            return Ok(None);
        }
        send_without_arguments(env, input, c"to_i").map(Some)
    })();
    match result {
        Ok(Some(value)) if is_integer(value) => Ok(value),
        Ok(Some(value)) if raise => {
            integer_conversion_error(env, IntegerConversionError::InvalidConversion, input, value)
        }
        Ok(None) if raise => {
            integer_conversion_error(env, IntegerConversionError::NoConversion, input, Value::NIL)
        }
        Err(error) if raise => Err(error),
        _ => Ok(Value::NIL),
    }
}

pub(crate) fn kernel_integer(
    env: *mut c_void, input: Value, base: Option<Value>, raise: bool, ) -> RubyResult<Value> {
    let radix = match base {
        Some(base) => integer_radix(env, base)?,
        None => 0,
    };
    if unsafe { crate::object::is_string(input) } {
        return parse_integer(env, input, radix, raise);
    }
    if radix != 0 {
        return if raise {
            integer_conversion_error(env, IntegerConversionError::BaseForNonString, input, Value::NIL)
        } else {
            Ok(Value::NIL)
        };
    }

    if is_integer(input) {
        return Ok(input);
    }
    if let Some(number) = float_operand(input) {
        if !raise && !number.is_finite() {
            return Ok(Value::NIL);
        }
        return float_to_integer(env, number);
    }
    convert_to_integer(env, input, raise)
}

/// # Safety
/// The environment and input must stay live through Ruby conversion.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_integer(
    env: *mut c_void, input: Value, base: Value, has_base: bool, raise: bool,
    payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(kernel_integer(env, input, has_base.then_some(base), raise), payload) }
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native bindings supply the variants.
enum CollectionConversion {
    Array,
    Hash,
    String,
}

impl CollectionConversion {
    fn target(&self) -> (c_int, &'static CStr) {
        match self {
            Self::Array => (ARRAY, c"Array"),
            Self::Hash => (HASH, c"Hash"),
            Self::String => (STRING, c"String"),
        }
    }

    fn methods(&self) -> &'static [&'static CStr] {
        match self {
            Self::Array => &[c"to_ary", c"to_a"],
            Self::Hash => &[c"to_hash"],
            Self::String => &[c"to_str", c"to_s"],
        }
    }
}

fn convert_collection(
    env: *mut c_void, input: Value, conversion: CollectionConversion, ) -> RubyResult<Value> {
    let (target_type, target_name) = conversion.target();
    let input_type = unsafe { nat_rust_value_type(input) };
    if input_type == target_type {
        return Ok(input);
    }
    if matches!(conversion, CollectionConversion::Hash) && input.is_nil() {
        return create_hash();
    }

    for &method in conversion.methods() {
        if let Some(output) = unsafe { call_optional_conversion(env, input, method) }? {
            if unsafe { nat_rust_value_type(output) } == target_type {
                return Ok(output);
            }
            if !output.is_nil() || method == c"to_s" {
                return conversion_error(env, input, target_name, ConversionError::BadResult(method, output));
            }
        }
    }

    match conversion {
        CollectionConversion::Array => singleton_array(env, input).map(|(_, array)| array),
        CollectionConversion::Hash if ArrayHandle::from_value(input).is_some_and(|array| array.len() == 0) => {
            create_hash()
        }
        _ => conversion_error(env, input, target_name, ConversionError::Missing),
    }
}

/// # Safety
///
/// The environment and input must stay live through Ruby conversion.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_convert_collection(
    env: *mut c_void, input: Value, conversion: CollectionConversion,
    payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(convert_collection(env, input, conversion), payload) }
}

fn raise_system_exit(env: *mut c_void, arguments: &[Value]) -> RubyResult<Value> {
    let class = top_level_constant(env, c"SystemExit")?;
    let exception = send_with_arguments(env, class, c"new", arguments)?;
    unsafe { raise_prepared(env, exception.to_bits()) }
}

fn kernel_exit(env: *mut c_void, status: Option<Value>) -> RubyResult<Value> {
    let status = match status {
        None => Value::from_fixnum(0),
        Some(status) if status.is_boolean() => status,
        Some(status) => coerce_value(env, status, ValueConversion::Integer)?,
    };
    let message = crate::format_start(c"exit")?;
    raise_system_exit(env, &[status, message])
}

fn kernel_abort(env: *mut c_void, message: Option<Value>) -> RubyResult<Value> {
    let status = Value::from_fixnum(1);
    let Some(message) = message else {
        return kernel_exit(env, Some(status));
    };
    let message = coerce_value(env, message, ValueConversion::String)?;
    let class = top_level_constant(env, c"SystemExit")?;
    let exception = send_with_arguments(env, class, c"new", &[status, message])?;
    let stderr = read_global(env, c"$stderr")?;
    send_with_arguments(env, stderr, c"puts", &[message])?;
    unsafe { raise_prepared(env, exception.to_bits()) }
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native binding selects the operation.
pub(crate) enum KernelExit {
    Exit,
    ExitBang,
    Abort,
}

/// # Safety
///
/// The environment and argument stay live across Ruby calls. Both outcome
/// slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_exit(
    env: *mut c_void, operation: KernelExit, argument: Value, has_argument: bool,
    payload: *mut u64,
) -> Status {
    let argument = has_argument.then_some(argument);
    let outcome = match operation {
        KernelExit::Exit => kernel_exit(env, argument),
        KernelExit::ExitBang => read_global(env, c"$NAT_at_exit_handlers")
            .and_then(|handlers| send_without_arguments(env, handlers, c"clear"))
            .and_then(|_| kernel_exit(env, argument)),
        KernelExit::Abort => kernel_abort(env, argument),
    };
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn nat_rust_collect_array_element(array: Value, value: Value, payload: *mut u64) -> Status;
}

fn push_element(array: Value, value: Value) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_array_element(array, value, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

unsafe fn kernel_p(env: *mut c_void, args: *const c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    if count == 0 {
        return Ok(Value::NIL);
    }
    let stdout = read_global(env, c"$stdout")?;
    if count == 1 {
        let value = unsafe { nat_rust_argument_value(args, 0) };
        let inspected = send_without_arguments(env, value, c"inspect")?;
        send_with_arguments(env, stdout, c"puts", &[inspected])?;
        return Ok(value);
    }
    let (_, result) = ArrayHandle::create(count)?;
    let (_, lines) = ArrayHandle::create(count)?;
    let mut index = 0;
    while index < count {
        let value = unsafe { nat_rust_argument_value(args, index) };
        push_element(result, value)?;
        let inspected = send_without_arguments(env, value, c"inspect")?;
        push_element(lines, inspected)?;
        index = index.wrapping_add(1);
    }
    let frame = unsafe { Args::push(&ArgsSource::array(lines), count, false) }?;
    send_frame(env, stdout, c"puts", &frame)?;
    Ok(result)
}

unsafe fn kernel_write(env: *mut c_void, args: *const c_void, puts: bool) -> RubyResult<Value> {
    let stdout = read_global(env, c"$stdout")?;
    if puts {
        let frame = unsafe { Args::copy_window(args, None) }?;
        return send_frame(env, stdout, c"puts", &frame);
    }
    if unsafe { Args::count(args) } == 0 {
        let line = read_global(env, c"$_")?;
        return send_with_arguments(env, stdout, c"write", &[line]);
    }
    // NATFIXME: Kernel#print should call IO#print once that no longer crashes.
    let frame = unsafe { Args::copy_window(args, None) }?;
    send_frame(env, stdout, c"write", &frame)
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native binding selects the operation.
pub(crate) enum KernelOutput {
    P,
    Print,
    Puts,
}

/// # Safety
///
/// The environment and native argument frame stay live across Ruby calls.
/// Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_output(
    env: *mut c_void, operation: KernelOutput, args: *const c_void, payload: *mut u64,
) -> Status {
    let outcome = match operation {
        KernelOutput::P => unsafe { kernel_p(env, args) },
        KernelOutput::Print => unsafe { kernel_write(env, args, false) },
        KernelOutput::Puts => unsafe { kernel_write(env, args, true) },
    };
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn kernel_extend(env: *mut c_void, receiver: Value, args: *const c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    let mut index = 0;
    while index < count {
        let module = unsafe { nat_rust_argument_value(args, index) };
        if unsafe { nat_rust_value_type(module) } != MODULE {
            return conversion_error(env, module, c"Module", ConversionError::WrongType);
        }
        index = index.wrapping_add(1);
    }
    while index > 0 {
        index = index.wrapping_sub(1);
        let module = unsafe { nat_rust_argument_value(args, index) };
        send_with_arguments(env, module, c"extend_object", &[receiver])?;
        if responds_to(env, module, c"extended")? {
            send_with_arguments(env, module, c"extended", &[receiver])?;
        }
    }
    Ok(receiver)
}

fn kernel_initialize_copy(env: *mut c_void, receiver: Value, source: Value) -> RubyResult<Value> {
    if receiver.to_bits() == source.to_bits() {
        return Ok(receiver);
    }
    assert_not_frozen(env, receiver)?;
    if unsafe { nat_rust_value_class(receiver) != nat_rust_value_class(source) } {
        let mut detail = 0;
        let status = unsafe { initialize_copy_class_error(env, &mut detail) };
        return read_value_outcome(status, detail);
    }
    Ok(receiver)
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native binding selects the operation.
pub(crate) enum KernelObjectOperation {
    Class,
    Extend,
    InitializeCopy,
}

/// # Safety
///
/// The environment, receiver, and native argument frame stay live across
/// Ruby calls. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_kernel_object_operation(
    env: *mut c_void, operation: KernelObjectOperation, receiver: Value, args: *const c_void,
    payload: *mut u64,
) -> Status {
    let outcome = match operation {
        KernelObjectOperation::Class => {
            let class = unsafe { nat_rust_value_class(receiver) };
            Ok(if class.is_null() { Value::NIL } else { Value::from_bits(class as u64) })
        }
        KernelObjectOperation::Extend => unsafe { kernel_extend(env, receiver, args) },
        KernelObjectOperation::InitializeCopy => {
            kernel_initialize_copy(env, receiver, unsafe { nat_rust_argument_value(args, 0) })
        }
    };
    unsafe { write_value_outcome(outcome, payload) }
}

use crate::process_module::{getrusage, ResourceUsage, TimeValue};

const RESOURCE_COUNTERS: [&CStr; 14] = [
    c"maxrss", c"ixrss", c"idrss", c"isrss", c"minflt", c"majflt", c"nswap",
    c"inblock", c"oublock", c"msgsnd", c"msgrcv", c"nsignals", c"nvcsw", c"nivcsw",
];

// Natalie's process resource counters as a Hash, or nil if unavailable.
fn resource_usage(env: *mut c_void) -> RubyResult<Value> {
    let mut usage = ResourceUsage {
        user_time: TimeValue::ZERO,
        system_time: TimeValue::ZERO,
        counters: [0; 14],
    };
    if unsafe { getrusage(0, &mut usage) } != 0 {
        return Ok(Value::NIL);
    }
    let hash = create_hash()?;
    let mut index: usize = 0;
    while let (Some(name), Some(&count)) = (RESOURCE_COUNTERS.get(index), usage.counters.get(index)) {
        let key = crate::format_start(name)?;
        crate::hash_object::store_pair(env, hash, key, Value::from_fixnum(count as i64))?;
        index = index.wrapping_add(1);
    }
    Ok(hash)
}

// Kernel#sleep(seconds = nil): defers to a fiber scheduler when one applies,
// otherwise sleeps the thread. Integers, Floats, Rationals, and objects with
// divmod are accepted.
fn kernel_sleep(env: *mut c_void, length: Option<Value>) -> RubyResult<Value> {
    extern "C" {
        fn nat_rust_fiber_scheduler_is_relevant() -> bool;
        fn nat_rust_fiber_scheduler() -> Value;
    }
    if unsafe { nat_rust_fiber_scheduler_is_relevant() } {
        let scheduler = unsafe { nat_rust_fiber_scheduler() };
        return match length {
            Some(length) => send_with_arguments(env, scheduler, c"kernel_sleep", &[length]),
            None => send_with_arguments(env, scheduler, c"kernel_sleep", &[]),
        };
    }
    let Some(length) = length.filter(|length| !length.is_nil()) else {
        return crate::thread_object::sleep(env, -1.0, Value::NIL);
    };
    let is_a = |class: &CStr| -> RubyResult<bool> {
        let class = crate::top_level_constant(env, class)?;
        Ok(send_with_arguments(env, length, c"is_a?", &[class])?.is_truthy())
    };
    let seconds = if unsafe { crate::object::is_integer(length) } || is_a(c"Float")? || is_a(c"Rational")? {
        crate::numeric_double(env, send_with_arguments(env, length, c"to_f", &[])?)?
    } else if crate::responds_to(env, length, c"divmod")? {
        let parts = send_with_arguments(env, length, c"divmod", &[Value::from_fixnum(1)])?;
        let whole = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(0)])?;
        let fraction = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(1)])?;
        let whole = crate::numeric_double(env, send_with_arguments(env, whole, c"to_f", &[])?)?;
        let fraction = crate::numeric_double(env, send_with_arguments(env, fraction, c"to_f", &[])?)?;
        whole + fraction
    } else {
        let message = crate::format_start(c"can't convert ")?;
        let class = send_with_arguments(env, length, c"class", &[])?;
        send_with_arguments(env, message, c"<<", &[send_with_arguments(env, class, c"inspect", &[])?])?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" into time interval")?])?;
        let error = crate::top_level_constant(env, c"TypeError")?;
        let exception = send_with_arguments(env, error, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    };
    if seconds < 0.0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"time interval must not be negative");
    }
    crate::thread_object::sleep(env, seconds, Value::NIL)
}

// Kernel#__dir__: the directory of the calling file, or "." under -e.
fn kernel_dir(env: *mut c_void) -> RubyResult<Value> {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
        fn nat_rust_file_expand_path_operation(
            env: *mut c_void, path: Value, directory: Value, payload: *mut u64,
        ) -> Status;
    }
    let (file, _) = unsafe { crate::env::env_file_line(env) };
    if file.is_null() {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"could not get current directory");
    }
    let length = unsafe { strlen(file) };
    let bytes = file.cast::<u8>();
    if length == 2 && unsafe { bytes.read() == b'-' && bytes.wrapping_add(1).read() == b'e' } {
        return crate::format_start(c".");
    }
    let relative = crate::string_object::string_from_bytes(bytes, length, crate::string_object::utf8_encoding())?;
    let mut detail = 0;
    let status = unsafe { nat_rust_file_expand_path_operation(env, relative, Value::NIL, &mut detail) };
    let absolute = read_value_outcome(status, detail)?;
    let slash = send_with_arguments(env, absolute, c"rindex", &[crate::format_start(c"/")?])?;
    match slash.as_fixnum() {
        Some(index) => send_with_arguments(env, absolute, c"[]", &[Value::from_fixnum(0), Value::from_fixnum(index)]),
        None => Ok(absolute),
    }
}

crate::rust_method::rust_method!(nat_rust_kernel_sleep, |env, _, args, _, _| {
    kernel_sleep(env, if args.len() > 0 { Some(args.get(0)) } else { None })
});
crate::rust_method::rust_method!(nat_rust_kernel_dir, |env, _, _, _, _| kernel_dir(env));

fn kernel_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

// The `exception:` keyword of Integer(), Float(), Rational(), and Complex():
// true unless given, and only true or false.
fn exception_option(env: *mut c_void, keywords: &crate::rust_method::Keywords) -> RubyResult<bool> {
    let Some(value) = keywords.get(0) else { return Ok(true) };
    if value.to_bits() == Value::from_bool(true).to_bits() {
        return Ok(true);
    }
    if value.to_bits() == Value::from_bool(false).to_bits() {
        return Ok(false);
    }
    let message = crate::format_start(c"expected true or false as exception: ")?;
    send_with_arguments(env, message, c"<<", &[send_with_arguments(env, value, c"inspect", &[])?])?;
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = send_with_arguments(env, class, c"new", &[message])?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }.map(|_| false)
}

type NumericPair = unsafe extern "C" fn(*mut c_void, Value, Value, bool, bool, *mut u64) -> Status;

fn numeric_pair(
    env: *mut c_void, args: &crate::rust_method::MethodArgs, keywords: &crate::rust_method::Keywords, convert: NumericPair,
    ) -> RubyResult<Value> {
    let raise = exception_option(env, keywords)?;
    let has_second = args.len() > 1;
    let second = if has_second { args.get(1) } else { Value::NIL };
    kernel_outcome(|payload| unsafe { convert(env, args.get(0), second, has_second, raise, payload) })
}

fn exit_method(env: *mut c_void, args: &crate::rust_method::MethodArgs, operation: KernelExit) -> RubyResult<Value> {
    let has_argument = args.len() > 0;
    let argument = if has_argument { args.get(0) } else { Value::NIL };
    kernel_outcome(|payload| unsafe { nat_rust_kernel_exit(env, operation, argument, has_argument, payload) })
}

fn object_operation(env: *mut c_void, receiver: Value, args: &crate::rust_method::MethodArgs, operation: KernelObjectOperation) -> RubyResult<Value> {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_object_operation(env, operation, receiver, args.frame(), payload) })
}

crate::rust_method::rust_method!(nat_rust_kernel_complex_method, |env, _, args, keywords, _| numeric_pair(env, &args, &keywords, nat_rust_kernel_complex));
crate::rust_method::rust_method!(nat_rust_kernel_integer_method, |env, _, args, keywords, _| numeric_pair(env, &args, &keywords, nat_rust_kernel_integer));
crate::rust_method::rust_method!(nat_rust_kernel_rational_method, |env, _, args, keywords, _| numeric_pair(env, &args, &keywords, nat_rust_kernel_rational));
crate::rust_method::rust_method!(nat_rust_kernel_float_method, |env, _, args, keywords, _| {
    let raise = exception_option(env, &keywords)?;
    kernel_outcome(|payload| unsafe { nat_rust_kernel_float(env, args.get(0), raise, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_array_method, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::Array, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_hash_method, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::Hash, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_string_method, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::String, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_p, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_output(env, KernelOutput::P, args.frame(), payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_print, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_output(env, KernelOutput::Print, args.frame(), payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_puts, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_output(env, KernelOutput::Puts, args.frame(), payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_abort, |env, _, args, _, _| exit_method(env, &args, KernelExit::Abort));
crate::rust_method::rust_method!(nat_rust_kernel_exit_method, |env, _, args, _, _| exit_method(env, &args, KernelExit::Exit));
crate::rust_method::rust_method!(nat_rust_kernel_exit_bang, |env, _, args, _, _| exit_method(env, &args, KernelExit::ExitBang));
crate::rust_method::rust_method!(nat_rust_kernel_tap_method, |env, receiver, _, _, block| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_tap(env, receiver, block, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_loop_method, |env, receiver, _, _, block| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_loop(env, receiver, block, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_class, |env, receiver, args, _, _| object_operation(env, receiver, &args, KernelObjectOperation::Class));
crate::rust_method::rust_method!(nat_rust_kernel_extend, |env, receiver, args, _, _| object_operation(env, receiver, &args, KernelObjectOperation::Extend));
crate::rust_method::rust_method!(nat_rust_kernel_initialize_copy, |env, receiver, args, _, _| {
    object_operation(env, receiver, &args, KernelObjectOperation::InitializeCopy)
});

fn ivar_method(
    env: *mut c_void, receiver: Value, args: &crate::rust_method::MethodArgs, operation: crate::instance_variables::IvarOperation,
    ) -> RubyResult<Value> {
    let name = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    kernel_outcome(|payload| unsafe { crate::instance_variables::nat_rust_reflect_ivar(env, receiver, name, value, operation, payload) })
}

crate::rust_method::rust_method!(nat_rust_kernel_throw_method, |env, _, args, _, _| {
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    kernel_outcome(|payload| unsafe { nat_rust_kernel_throw(env, args.get(0), value, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_raise_method, |env, _, args, _, _| {
    kernel_outcome(|payload| unsafe { nat_rust_kernel_raise(env, args.frame().cast_mut(), payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_dup, |env, receiver, _, _, _| {
    kernel_outcome(|payload| unsafe { crate::object::nat_rust_object_dup(env, receiver, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_send, |env, receiver, args, _, block| {
    kernel_outcome(|payload| unsafe { nat_rust_dynamic_send(env, receiver, args.frame().cast_mut(), block, false, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_public_send, |env, receiver, args, _, block| {
    kernel_outcome(|payload| unsafe { nat_rust_dynamic_send(env, receiver, args.frame().cast_mut(), block, true, payload) })
});
crate::rust_method::rust_method!(nat_rust_kernel_ivar_defined_p, |env, receiver, args, _, _| {
    ivar_method(env, receiver, &args, crate::instance_variables::IvarOperation::Defined)
});
crate::rust_method::rust_method!(nat_rust_kernel_ivar_get, |env, receiver, args, _, _| {
    ivar_method(env, receiver, &args, crate::instance_variables::IvarOperation::Get)
});
crate::rust_method::rust_method!(nat_rust_kernel_ivar_set, |env, receiver, args, _, _| {
    ivar_method(env, receiver, &args, crate::instance_variables::IvarOperation::Set)
});
crate::rust_method::rust_method!(nat_rust_kernel_ivars, |env, receiver, args, _, _| {
    ivar_method(env, receiver, &args, crate::instance_variables::IvarOperation::List)
});
crate::rust_method::rust_method!(nat_rust_kernel_remove_ivar, |env, receiver, args, _, _| {
    ivar_method(env, receiver, &args, crate::instance_variables::IvarOperation::Remove)
});

crate::rust_method::rust_method!(nat_rust_basic_object_not, |_, object, _, _, _| Ok(Value::from_bool(!object.is_truthy())));
crate::rust_method::rust_method!(nat_rust_basic_object_identical, |_, object, args, _, _| {
    Ok(Value::from_bool(object.to_bits() == args.get(0).to_bits()))
});
crate::rust_method::rust_method!(nat_rust_basic_object_neq, |env, object, args, _, _| {
    let equal = crate::send_with_arguments(env, object, c"==", &[args.get(0)])?;
    Ok(Value::from_bool(!equal.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_basic_object_initialize, |_, _, _, _, _| Ok(Value::NIL));
crate::rust_method::rust_method!(nat_rust_kernel_not_match, |env, object, args, _, _| {
    let matched = crate::send_with_arguments(env, object, c"=~", &[args.get(0)])?;
    Ok(Value::from_bool(!matched.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_kernel_frozen_p, |_, object, _, _, _| {
    Ok(Value::from_bool(unsafe { crate::object::nat_rust_value_is_frozen(object) }))
});
crate::rust_method::rust_method!(nat_rust_kernel_freeze, |_, object, _, _, _| {
    if !unsafe { crate::object::nat_rust_value_is_frozen(object) } {
        unsafe { crate::object::nat_rust_freeze_value(object) };
    }
    Ok(object)
});
crate::rust_method::rust_method!(nat_rust_kernel_block_given_p, |_, _, _, _, block| Ok(Value::from_bool(!block.is_null())));
crate::rust_method::rust_method!(nat_rust_basic_object_equal_p, |_, object, args, _, _| {
    extern "C" {
        fn nat_rust_catch_tags_equal(tag: Value, candidate: Value, payload: *mut u64) -> Status;
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_catch_tags_equal(object, args.get(0), &mut detail) };
    Ok(Value::from_bool(crate::read_outcome(status, detail)? != 0))
});

pub(crate) fn hex_text(number: u64) -> RubyResult<Value> {
    let mut digits = [0u8; 16];
    let mut count: usize = 0;
    let mut rest = number;
    loop {
        if let Some(slot) = digits.get_mut(count) {
            *slot = *b"0123456789abcdef".get((rest & 0xf) as usize).unwrap_or(&b'0');
        }
        count = count.wrapping_add(1);
        rest >>= 4;
        if rest == 0 {
            break;
        }
    }
    let mut text = crate::byte_buffer::Bytes::new();
    text.push(b'0');
    text.push(b'x');
    while count > 0 {
        count = count.wrapping_sub(1);
        text.push(digits.get(count).copied().unwrap_or(b'0'));
    }
    crate::string_object::string_from_bytes(text.data, text.length, unsafe { crate::string_object::nat_rust_ascii_encoding() })
}

pub(crate) fn default_inspect(env: *mut c_void, object: Value) -> RubyResult<Value> {
    extern "C" {
        fn nat_rust_module_inspect_string(module: Value, payload: *mut u64) -> Status;
    }
    let object_type = unsafe { crate::object::nat_rust_value_type(object) };
    if object_type == crate::object::MODULE || object_type == crate::object::CLASS {
        let name = crate::send_with_arguments(env, object, c"name", &[])?;
        if !name.is_nil() {
            return Ok(name);
        }
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_module_inspect_string(crate::object::real_class(object), &mut detail) };
    let class_name = crate::read_value_outcome(status, detail)?;
    let text = crate::format_start(c"#<")?;
    crate::send_with_arguments(env, text, c"<<", &[class_name])?;
    crate::send_with_arguments(env, text, c"<<", &[crate::format_start(c":")?])?;
    crate::send_with_arguments(env, text, c"<<", &[hex_text(object.to_bits())?])?;
    crate::send_with_arguments(env, text, c"<<", &[crate::format_start(c">")?])?;
    Ok(text)
}

pub(crate) fn djb2(bytes: *const u8, length: usize) -> u32 {
    let mut hash: u64 = 5381;
    let mut index = 0;
    while index < length {
        let byte = unsafe { bytes.add(index).read() } as i8 as i64 as u64;
        hash = (hash << 5).wrapping_add(hash).wrapping_add(byte);
        index = index.wrapping_add(1);
    }
    hash as u32
}

crate::rust_method::rust_method!(nat_rust_kernel_object_id, |_, object, _, _, _| {
    let bits = object.to_bits() as i64;
    crate::integer_methods::box_integer_magnitude(bits.unsigned_abs(), bits < 0)
});
crate::rust_method::rust_method!(nat_rust_kernel_is_a, |env, object, args, _, _| {
    let module = args.get(0);
    let module_type = unsafe { crate::object::nat_rust_value_type(module) };
    if module_type != crate::object::MODULE && module_type != crate::object::CLASS {
        return crate::integer_methods::integer_error(env, c"TypeError", c"class or module required");
    }
    Ok(Value::from_bool(unsafe { crate::object::nat_rust_value_is_a(object, module) }))
});
crate::rust_method::rust_method!(nat_rust_kernel_inspect, |env, object, _, _, _| default_inspect(env, object));
crate::rust_method::rust_method!(nat_rust_kernel_hash, |env, object, _, _, _| {
    use crate::object::{nat_rust_value_type, INTEGER, STRING, SYMBOL};
    let text = match unsafe { nat_rust_value_type(object) } {
        INTEGER | SYMBOL => crate::send_with_arguments(env, object, c"to_s", &[])?,
        STRING => object,
        _ => crate::send_with_arguments(env, object, c"inspect", &[])?,
    };
    let pointer = text.to_bits() as *mut c_void;
    let digest = unsafe { djb2(crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    Ok(Value::from_fixnum(digest as i64))
});

crate::rust_method::rust_method!(nat_rust_kernel_gets, |env, _, _, _, _| {
    let input = crate::read_global(env, c"$stdin")?;
    crate::send_with_arguments(env, input, c"gets", &[])
});
crate::rust_method::rust_method!(nat_rust_kernel_get_usage_method, |env, _, _, _, _| resource_usage(env));
crate::rust_method::rust_method!(nat_rust_kernel_spawn, |env, _, args, _, _| unsafe { crate::process_module::spawn(env, args.frame()) });

crate::rust_method::rust_method!(nat_rust_kernel_proc, |env, _, _, _, block| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"tried to create Proc object without a block");
    }
    crate::proc_object::proc_from_block(block, false)
});
crate::rust_method::rust_method!(nat_rust_kernel_lambda, |env, _, _, _, block| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"tried to create Proc object without a block");
    }
    crate::proc_object::proc_from_block(block, true)
});
crate::rust_method::rust_method!(nat_rust_kernel_at_exit, |env, _, _, _, block| {
    let handlers = crate::read_global(env, c"$NAT_at_exit_handlers")?;
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"called without a block");
    }
    let proc = crate::proc_object::proc_from_block(block, false)?;
    crate::send_with_arguments(env, handlers, c"push", &[proc])?;
    Ok(proc)
});

crate::rust_method::rust_method!(nat_rust_kernel_define_singleton_method, |env, object, args, _, block| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    let mut detail = 0;
    let status = unsafe { nat_rust_define_singleton_method(env, object, args.get(0), source, has_source, block, &mut detail) };
    crate::read_value_outcome(status, detail)
});

fn method_list(env: *mut c_void, object: Value, recur: Option<Value>, mask: u8) -> RubyResult<Value> {
    use crate::module_object::collect_names;
    match crate::object::existing_singleton_class(object) {
        Some(singleton) => collect_names(env, singleton, true, mask),
        None => collect_names(env, crate::object::real_class(object), recur.map_or(true, |value| value.is_truthy()), mask),
    }
}

fn first_argument(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 { Some(args.get(0)) } else { None }
}

crate::rust_method::rust_method!(nat_rust_kernel_methods, |env, object, args, _, _| {
    use crate::module_object::{collect_names, REFLECT_PROTECTED, REFLECT_PUBLIC};
    let regular = first_argument(&args).map_or(true, |value| value.is_truthy());
    let singleton = crate::object::existing_singleton_class(object);
    if regular {
        let module = singleton.unwrap_or_else(|| crate::object::real_class(object));
        return collect_names(env, module, true, REFLECT_PUBLIC | REFLECT_PROTECTED);
    }
    match singleton {
        Some(singleton) => collect_names(env, singleton, false, REFLECT_PUBLIC | REFLECT_PROTECTED),
        None => Ok(crate::array_object::ArrayHandle::create(0)?.1),
    }
});
crate::rust_method::rust_method!(nat_rust_kernel_private_methods, |env, object, args, _, _| {
    method_list(env, object, first_argument(&args), crate::module_object::REFLECT_PRIVATE)
});
crate::rust_method::rust_method!(nat_rust_kernel_protected_methods, |env, object, args, _, _| {
    method_list(env, object, first_argument(&args), crate::module_object::REFLECT_PROTECTED)
});
crate::rust_method::rust_method!(nat_rust_kernel_public_methods, |env, object, args, _, _| {
    method_list(env, object, first_argument(&args), crate::module_object::REFLECT_PUBLIC)
});

crate::rust_method::rust_method!(nat_rust_kernel_singleton_methods, |_, object, args, _, _| {
    extern "C" {
        fn nat_rust_methods_table(module: *mut c_void) -> *const c_void;
        }
    let recur = if args.len() > 0 { args.get(0).is_truthy() } else { true };
    let (result_handle, result) = crate::array_object::ArrayHandle::create(0)?;
    let Some(singleton) = crate::object::existing_singleton_class(object) else { return Ok(result) };
    let mut class = singleton.to_bits() as *mut c_void;
    const VISIBLE: u32 = (1 << 1) | (1 << 2);
    loop {
        let (names_handle, names) = crate::array_object::ArrayHandle::create(0)?;
        {
            let _lock = crate::gc::GcLock::new();
            let mut detail = 0;
            let status = unsafe { crate::method::nat_rust_snapshot_method_names(nat_rust_methods_table(class).cast(), VISIBLE, names.to_bits() as *mut c_void, &mut detail) };
            crate::read_outcome(status, detail)?;
            let mut index = 0;
            while let Some(name) = names_handle.get(index) {
                let mut seen = false;
                let mut position = 0;
                while let Some(existing) = result_handle.get(position) {
                    if existing.to_bits() == name.to_bits() {
                        seen = true;
                        break;
                    }
                    position = position.wrapping_add(1);
                }
                if !seen {
                    unsafe { result_handle.push_locked(name) };
                }
                index = index.wrapping_add(1);
            }
        }
        if !recur {
            break;
        }
        let (mut is_iclass, mut is_hollow) = (false, false);
        let next = unsafe { crate::module_object::nat_rust_read_ancestor_links(class, &mut is_iclass, &mut is_hollow) };
        if next.is_null() {
            break;
        }
        unsafe { crate::module_object::nat_rust_read_ancestor_links(next, &mut is_iclass, &mut is_hollow) };
        if !(is_iclass || unsafe { crate::module_object::nat_rust_cvar_singleton_scope(next) }) {
            break;
        }
        class = next;
    }
    Ok(result)
});

fn caller_method_name(env: *mut c_void, original: bool) -> RubyResult<Value> {
    let method = unsafe { crate::env::nat_rust_env_current_method(crate::env::caller_environment(env)) };
    if method.is_null() {
        return Ok(Value::NIL);
    }
    let mut detail = 0;
    let status = unsafe { crate::method::nat_rust_method_text(method, u8::from(original), &mut detail) };
    let name = read_value_outcome(status, detail)?;
    crate::send_with_arguments(env, name, c"to_sym", &[])
}

crate::rust_method::rust_method!(nat_rust_kernel_callee, |env, _, _, _, _| caller_method_name(env, false));
crate::rust_method::rust_method!(nat_rust_kernel_method_name, |env, _, _, _, _| caller_method_name(env, true));
crate::rust_method::rust_method!(nat_rust_kernel_global_variables, |_, _, _, _, _| {
    let _lock = crate::gc::GcLock::new();
    let mut detail = 0;
    let status = unsafe { crate::global_env::nat_rust_list_globals(nat_rust_global_variables_table().cast(), &mut detail) };
    read_value_outcome(status, detail)
});

crate::rust_method::rust_method!(nat_rust_kernel_binding, |env, _, _, _, _| crate::env::new_binding(env));

unsafe fn complex_conversion_error_status(env: *mut c_void, error: ComplexConversionError, input: Value, converted: Value, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        ComplexConversionError::NilArgument => raise(env, c"TypeError", &[Part::Text(b"can't convert nil into Complex")]),
        ComplexConversionError::NonReal => raise(env, c"TypeError", &[Part::Text(b"not a real")]),
        ComplexConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Complex")])
        }
        ComplexConversionError::InvalidConversion => {
            let parts = [
                Part::Text(b"can't convert "), Part::ClassOf(input), Part::Text(b" to Complex ("), Part::ClassOf(input),
                Part::Text(b"#to_c gives "), Part::ClassOf(converted), Part::Text(b")"),
            ];
            raise(env, c"TypeError", &parts)
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn rational_conversion_error_status(env: *mut c_void, error: RationalConversionError, input: Value, converted: Value, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RationalConversionError::NilArgument => raise(env, c"TypeError", &[Part::Text(b"can't convert nil into Rational")]),
        RationalConversionError::NotInteger => raise(env, c"TypeError", &[Part::Text(b"not an integer")]),
        RationalConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Rational")])
        }
        RationalConversionError::InvalidConversion => {
            let parts = [
                Part::Text(b"can't convert "), Part::ClassOf(input), Part::Text(b" to Rational ("), Part::ClassOf(input),
                Part::Text(b"#to_r gives "), Part::ClassOf(converted), Part::Text(b")"),
            ];
            raise(env, c"TypeError", &parts)
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn float_conversion_error(env: *mut c_void, input: Value, converted: Value, invalid_result: bool, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = if invalid_result {
        let parts = [
            Part::Text(b"can't convert "), Part::ClassOf(input), Part::Text(b" to Float ("), Part::ClassOf(input),
            Part::Text(b"#to_f gives "), Part::ClassOf(converted), Part::Text(b")"),
        ];
        raise(env, c"TypeError", &parts)
    } else {
        raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Float")])
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn initialize_copy_class_error(env: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"initialize_copy should take same class object")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn singleton_method_body_error(env: *mut c_void, source: Value, supplied: bool, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = if supplied {
        let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(source), Part::Text(b" (expected Proc/Method/UnboundMethod)")];
        raise(env, c"TypeError", &parts)
    } else {
        raise(env, c"ArgumentError", &[Part::Text(b"called without a block")])
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn tap_missing_block(env: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"LocalJumpError", &[Part::Text(b"no block given (yield)")]);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe extern "C" fn infinite_size_block(_: *mut c_void, _: Value, _: Value, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(crate::float_object::box_float(f64::INFINITY), payload) }
}

// The exception for Kernel#raise: takes cause: out of the keywords, checks
// the remaining argument count, and builds the exception from the rest.
/// # Safety
///
/// `args` must be a live C++ Args and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_create_exception_for_raise(env: *mut c_void, args: *mut c_void, current: *mut c_void, payload: *mut u64) -> Status {
    let mut start = 0;
    let mut has_keywords = false;
    let length = unsafe { crate::args::nat_rust_argument_window(args, &mut start, &mut has_keywords) };
    let mut count = length;
    let mut kwargs = Value::NIL;
    if has_keywords && length > 0 {
        let last = unsafe { crate::args::nat_rust_argument_value(args, length.wrapping_sub(1)) };
        if unsafe { crate::object::nat_rust_value_type(last) } == crate::object::HASH {
            kwargs = last;
            count = length.wrapping_sub(1);
        }
    }
    let outcome = (|| {
        let mut cause = Value::NIL;
        let mut has_cause = false;
        if !kwargs.is_nil() {
            let key = crate::value::intern_method_name(c"cause")?;
            if let Some(value) = unsafe { crate::hash_object::lookup(env, kwargs.to_bits() as *mut c_void, key) }? {
                cause = value;
                has_cause = true;
                send_with_arguments(env, kwargs, c"delete", &[key])?;
            }
        }
        let mut detail = 0;
        let status = unsafe { crate::args::nat_rust_check_argc(env, count, 0, 3, core::ptr::null(), 0, &mut detail) };
        read_outcome(status, detail)?;
        let empty = kwargs.is_nil() || send_with_arguments(env, kwargs, c"empty?", &[])?.is_truthy();
        let keywords = if empty { core::ptr::null_mut() } else { kwargs.to_bits() as *mut c_void };
        let status = unsafe {
            crate::exception_object::nat_rust_exception_for_raise(env, args, count, keywords, cause, has_cause, current, &mut detail)
        };
        read_outcome(status, detail)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

// Shifts send's method name off the arguments, as a Symbol.
unsafe fn nat_rust_take_send_name(env: *mut c_void, args: *mut c_void, payload: *mut u64) -> Status {
    use crate::args::{nat_rust_remove_keyword_arg, nat_rust_take_arg, ArgTake, ArgsCursor};
    let outcome = (|| {
        let mut start = 0;
        let mut has_keywords = false;
        let count = unsafe { crate::args::nat_rust_argument_window(args, &mut start, &mut has_keywords) };
        let mut detail = 0;
        let status = unsafe { crate::args::nat_rust_check_argc(env, count, 1, usize::MAX, core::ptr::null(), 0, &mut detail) };
        read_outcome(status, detail)?;
        let cursor = unsafe { &mut *args.cast::<ArgsCursor>() };
        let mut index = 0;
        let first = match unsafe { nat_rust_take_arg(cursor, true, true, &mut index) } {
            ArgTake::Keyword => {
                let hash = unsafe { crate::args::nat_rust_argument_value(args, count.wrapping_sub(1)) };
                unsafe { nat_rust_remove_keyword_arg(cursor) };
                hash
            }
            _ => unsafe { (*crate::args::nat_rust_current_arg_stack()).get(index).unwrap_or(Value::NIL) },
        };
        crate::module_object::symbol_argument(env, first).map(|symbol| symbol.to_bits())
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_global_variables_table() -> *const c_void {
    unsafe { (*crate::global_env::global_env_data()).global_variables }
}
