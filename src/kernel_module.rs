use crate::object::Gc;
use crate::{
    args::Args,
    array_object::{singleton_array, ArrayObject},
    assert_not_frozen, box_complex, box_rational,
    complex_object::complex_parts,
    env::{current_exception, has_catch},
    float_object::{box_float, float_operand, float_to_integer, float_to_rational},
    hash_object::create_hash,
    integer_methods::{integer_float, integer_ratio_to_float, is_integer},
    module_object::{define_copied_method, define_method_name, nat_rust_read_method_body, MethodBody},
    object::{dispatch_class, singleton_class, type_of, value_class, ARRAY, HASH, MODULE, STRING},
    rational_object::{divide_rational_parts, integer_or_rational_parts, rational_parts},
    read_global, read_value_outcome, responds_to, send_frame, send_operation, send_with_arguments, send_without_arguments,
    string_object::{parse_complex, parse_float, parse_integer, parse_rational},
    throw_catch_exception, top_level_constant,
    value::{
        call_optional_conversion, call_respond_hook, coerce_value, conversion_error, forward_send, intern_method_name, probe_method,
        ConversionError, ValueConversion,
    },
    write_value_outcome, Block, RubyExit, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void, CStr};

pub(crate) fn nat_rust_define_singleton_method(
    env: crate::env::EnvRef,
    receiver: Value,
    name: Value,
    source: Value,
    has_source: bool,
    block: Option<crate::block::BlockRef>,
) -> RubyResult<Value> {
    let outcome = (|| {
        let body = if has_source {
            match nat_rust_read_method_body(source) {
                MethodBody::Proc(proc_block) => proc_block,
                MethodBody::Method(method) => {
                    let name = define_method_name(env, name)?;
                    let singleton = singleton_class(env, receiver)?;
                    return define_copied_method(env, singleton, name.to_bits() as *mut c_void, method);
                }
                MethodBody::Invalid => {
                    return singleton_method_body_error(env, source, true);
                }
            }
        } else {
            block
        };
        let Some(body) = body else { return singleton_method_body_error(env, source, has_source) };

        let name = define_method_name(env, name)?;
        let singleton = singleton_class(env, receiver)?;
        if crate::object::value_is_frozen(singleton) {
            return crate::errors::raise(
                env,
                c"FrozenError",
                &[crate::errors::Part::Text(b"can't modify frozen object: "), crate::errors::Part::Display(receiver)],
            );
        }
        crate::module_object::define_block_body(env, singleton, name.to_bits() as *mut c_void, body, None)?;
        Ok(name)
    })();
    outcome
}

pub(crate) fn respond_to_method(env: crate::env::EnvRef, receiver: Value, name: Value, include_all: bool) -> RubyResult<bool> {
    const PUBLIC: core::ffi::c_int = 2;
    let symbol = define_method_name(env, name)?;
    let klass = dispatch_class(receiver);
    let found = probe_method(env, klass, symbol.to_bits() as *mut c_void)?;
    if found.method.is_some() && (found.visibility == PUBLIC || include_all) {
        return Ok(true);
    }
    let hook = intern_method_name(c"respond_to_missing?")?;
    let handler = probe_method(env, klass, hook.to_bits() as *mut c_void)?;
    if !crate::value::custom_respond_to_missing(handler.method) {
        return Ok(false);
    }
    call_respond_hook(env, receiver, hook, symbol, include_all)
}

pub(crate) fn nat_rust_respond_to(env: crate::env::EnvRef, receiver: Value, name: Value, include_all: bool) -> RubyResult<Value> {
    let result = respond_to_method(env, receiver, name, include_all);
    result.map(Value::from_bool)
}

pub(crate) fn nat_rust_dynamic_send(
    env: crate::env::EnvRef,
    receiver: Value,
    args: &crate::args::NativeArgs,
    block: Option<crate::block::BlockRef>,
    public_only: bool,
    payload: &mut u64,
) -> Status {
    let status = crate::write_outcome(nat_rust_take_send_name(env, args), payload);
    if !matches!(status, Status::Ok) {
        return status;
    }
    let name = crate::symbol_object::SymbolRef::expect(Value::from_bits(*payload));
    let outcome = (|| {
        let frame = Args::copy_window(args, None)?;
        let caller = crate::env::caller_or_self(env);
        forward_send(caller, receiver, name, &frame, block, public_only)
    })();
    write_value_outcome(outcome, payload)
}

pub(crate) fn nat_rust_kernel_raise(env: crate::env::EnvRef, args: &crate::args::NativeArgs) -> RubyResult<Value> {
    let current = current_exception(env);
    let outcome = (|| {
        let (exception, cause) = unsafe { nat_rust_create_exception_for_raise(env, args, current) }?;
        crate::env::raise_exception_with_cause(env, exception, cause)
    })();
    outcome
}

fn run_catch(block: &Block, tag: Value) -> RubyResult<Value> {
    let result = block.run(&[tag]);
    let Err(RubyExit::Throw(jump)) = result else {
        return result;
    };
    unsafe { throw_catch_exception::matching_value(jump, tag) }?.ok_or(RubyExit::Throw(jump))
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
    let mut frame = crate::env::StackEnv::catch_frame(Some(env), tag);
    let block = unsafe { Block::new(frame.as_env(), block.cell()) };
    run_catch(&block, tag)
});

fn throw(env: crate::env::EnvRef, tag: Value, value: Value) -> RubyResult<Value> {
    if has_catch(env, tag)? {
        Err(throw_catch_exception::new_exit(tag, value))
    } else {
        let message = crate::errors::message(env, &[crate::errors::Part::Text(b"uncaught throw "), crate::errors::Part::Inspect(tag)])?;
        let class = crate::top_level_constant(env, c"UncaughtThrowError")?;
        let exception = send_with_arguments(env, class, c"new", &[tag, value, message])?;
        crate::env::raise_exception(env, exception)
    }
}

pub(crate) fn nat_rust_kernel_throw(env: crate::env::EnvRef, tag: Value, value: Value) -> RubyResult<Value> {
    let result = throw(env, tag, value);
    result
}

fn run_loop(block: &Block) -> RubyResult<Value> {
    // Each pass is an interrupt checkpoint, as in a `while` loop, so
    // Thread#kill and Thread#raise reach a thread spinning in `loop`.
    let checkpoint = |env: crate::env::EnvRef| {
        crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::NonBlocking).map(|_| ())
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
        if !crate::object::value_is_a(Value::from_bits(exception), stop_iteration) {
            return Err(exit);
        }
        crate::global_env::set_rescued(true);
        return send_with_arguments(block.env, Value::from_bits(exception), c"result", &[]);
    }
}

pub(crate) fn nat_rust_kernel_loop(env: crate::env::EnvRef, receiver: Value, block: crate::Block<'_>, payload: &mut u64) -> Status {
    if block.is_null() {
        let outcome = crate::block::sized_enumerator(env, receiver, c"loop", &[], Some(infinite_size_block), Value::NIL);
        return crate::write_value_outcome(outcome, payload);
    }
    write_value_outcome(run_loop(&block), payload)
}

fn tap(block: &Block, receiver: Value) -> RubyResult<Value> {
    block.run(&[receiver])?;
    Ok(receiver)
}

pub(crate) fn nat_rust_kernel_tap(env: crate::env::EnvRef, receiver: Value, block: crate::Block<'_>, payload: &mut u64) -> Status {
    if block.is_null() {
        return crate::write_value_outcome(tap_missing_block(env), payload);
    }
    write_value_outcome(tap(&block, receiver), payload)
}

// Keep these tags in sync with kernel_module.cpp.
enum ComplexConversionError {
    NilArgument,
    NonReal,
    NoConversion,
    InvalidConversion,
}

fn complex_conversion_error(env: crate::env::EnvRef, error: ComplexConversionError, input: Value, converted: Value) -> RubyResult<Value> {
    complex_conversion_error_status(env, error, input, converted)
}

fn builtin_real(value: Value) -> bool {
    is_integer(value) || float_operand(value).is_some() || rational_parts(value).is_some()
}

fn numeric_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    if builtin_real(value) || complex_parts(value).is_some() {
        return Ok(true);
    }
    if !responds_to(env, value, c"real?")? {
        return Ok(false);
    }
    let numeric = crate::top_level_constant(env, c"Numeric")?;
    Ok(crate::object::value_is_a(value, numeric))
}

fn real_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    if builtin_real(value) {
        return Ok(true);
    }
    if complex_parts(value).is_some() {
        return Ok(false);
    }
    Ok(send_without_arguments(env, value, c"real?")?.is_truthy())
}

fn parse_complex_argument(env: crate::env::EnvRef, value: Value, raise: bool) -> RubyResult<Value> {
    if !crate::object::is_string(value) {
        return Ok(value);
    }
    parse_complex(env, value, true, raise)
}

fn numeric_zero(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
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

fn exact_zero(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    Ok(float_operand(value).is_none() && numeric_zero(env, value)?)
}

fn unwrap_exact_real(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if let Some((real, imaginary)) = complex_parts(value) {
        if exact_zero(env, imaginary)? {
            return Ok(real);
        }
    }
    Ok(value)
}

fn convert_to_complex(env: crate::env::EnvRef, input: Value, raise: bool) -> RubyResult<Value> {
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

fn kernel_complex(env: crate::env::EnvRef, real: Value, imaginary: Option<Value>, raise: bool) -> RubyResult<Value> {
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
            if numeric_zero(env, first_imaginary)? && numeric_zero(env, second_imaginary)? =>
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
    env: crate::env::EnvRef,
    real: Value,
    imaginary: Value,
    has_imaginary: bool,
    raise: bool,
    payload: &mut u64,
) -> Status {
    let imaginary = has_imaginary.then_some(imaginary);
    write_value_outcome(kernel_complex(env, real, imaginary, raise), payload)
}

// Keep these tags in sync with kernel_module.cpp.
enum RationalConversionError {
    NilArgument,
    NotInteger,
    NoConversion,
    InvalidConversion,
}

fn rational_conversion_error(
    env: crate::env::EnvRef,
    error: RationalConversionError,
    input: Value,
    converted: Value,
    raise: bool,
) -> RubyResult<Value> {
    if !raise {
        return Ok(Value::NIL);
    }
    rational_conversion_error_status(env, error, input, converted)
}

#[derive(Clone, Copy)]
enum RationalArgument {
    Single,
    Numerator,
    Denominator,
}

fn rational_operand(env: crate::env::EnvRef, input: Value, argument: RationalArgument, raise: bool) -> RubyResult<Value> {
    let input = unwrap_exact_real(env, input)?;
    if integer_or_rational_parts(input).is_some() {
        return Ok(input);
    }
    if let Some(number) = float_operand(input) {
        return float_to_rational(env, number);
    }
    if crate::object::is_string(input) {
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

pub(crate) fn kernel_rational(env: crate::env::EnvRef, numerator: Value, denominator: Option<Value>, raise: bool) -> RubyResult<Value> {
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
        return if is_integer(numerator) { box_rational(numerator, one) } else { Ok(numerator) };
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
    let numerator = if is_integer(numerator) { box_rational(numerator, one)? } else { numerator };
    send_operation(env, numerator, c"/", denominator)
}

/// # Safety
/// The environment and supplied values must stay live through Ruby calls,
/// and both writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_kernel_rational(
    env: crate::env::EnvRef,
    numerator: Value,
    denominator: Value,
    has_denominator: bool,
    raise: bool,
    payload: &mut u64,
) -> Status {
    let denominator = has_denominator.then_some(denominator);
    write_value_outcome(kernel_rational(env, numerator, denominator, raise), payload)
}

pub(crate) fn kernel_float(env: crate::env::EnvRef, input: Value, raise: bool) -> RubyResult<Value> {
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
    if crate::object::is_string(input) {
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
        Ok(result) if raise => float_conversion_error(env, input, result.unwrap_or(Value::NIL), result.is_some()),
        Err(error) if raise => Err(error),
        _ => Ok(Value::NIL),
    }
}

/// # Safety The environment and input must stay live through Ruby conversion.
fn nat_rust_kernel_float(env: crate::env::EnvRef, input: Value, raise: bool) -> RubyResult<Value> {
    kernel_float(env, input, raise)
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

fn integer_conversion_error<T>(env: crate::env::EnvRef, error: IntegerConversionError, input: Value, converted: Value) -> RubyResult<T> {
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
            env,
            c"TypeError",
            &[
                Part::Text(b"can't convert "),
                Part::ClassOf(input),
                Part::Text(b" to Integer ("),
                Part::ClassOf(input),
                Part::Text(b"#to_int gives "),
                Part::ClassOf(converted),
                Part::Text(b")"),
            ],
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
            raise(
                env,
                c"RangeError",
                &[Part::Text(b"float "), Part::Text(text.get(..length).unwrap_or(&[])), Part::Text(b" out of range of integer")],
            )
        }
        IntegerConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Integer")])
        }
        IntegerConversionError::InvalidConversion => raise(
            env,
            c"TypeError",
            &[
                Part::Text(b"can't convert "),
                Part::ClassOf(input),
                Part::Text(b" to Integer ("),
                Part::ClassOf(input),
                Part::Text(b"#to_i gives "),
                Part::ClassOf(converted),
                Part::Text(b")"),
            ],
        ),
    }
}

fn integer_radix(env: crate::env::EnvRef, input: Value) -> RubyResult<c_int> {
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
            env,
            c"RangeError",
            &[
                crate::errors::Part::Text(b"integer "),
                crate::errors::Part::Integer(number),
                crate::errors::Part::Text(if number < 0 { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" }),
            ],
        ),
    }
}

fn convert_to_integer(env: crate::env::EnvRef, input: Value, raise: bool) -> RubyResult<Value> {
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
        Ok(Some(value)) if raise => integer_conversion_error(env, IntegerConversionError::InvalidConversion, input, value),
        Ok(None) if raise => integer_conversion_error(env, IntegerConversionError::NoConversion, input, Value::NIL),
        Err(error) if raise => Err(error),
        _ => Ok(Value::NIL),
    }
}

pub(crate) fn kernel_integer(env: crate::env::EnvRef, input: Value, base: Option<Value>, raise: bool) -> RubyResult<Value> {
    let radix = match base {
        Some(base) => integer_radix(env, base)?,
        None => 0,
    };
    if crate::object::is_string(input) {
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
    env: crate::env::EnvRef,
    input: Value,
    base: Value,
    has_base: bool,
    raise: bool,
    payload: &mut u64,
) -> Status {
    write_value_outcome(kernel_integer(env, input, has_base.then_some(base), raise), payload)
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

fn convert_collection(env: crate::env::EnvRef, input: Value, conversion: CollectionConversion) -> RubyResult<Value> {
    let (target_type, target_name) = conversion.target();
    let input_type = type_of(input);
    if input_type == target_type {
        return Ok(input);
    }
    if matches!(conversion, CollectionConversion::Hash) && input.is_nil() {
        return create_hash();
    }

    for &method in conversion.methods() {
        if let Some(output) = call_optional_conversion(env, input, method)? {
            if type_of(output) == target_type {
                return Ok(output);
            }
            if !output.is_nil() || method == c"to_s" {
                return conversion_error(env, input, target_name, ConversionError::BadResult(method, output));
            }
        }
    }

    match conversion {
        CollectionConversion::Array => singleton_array(env, input).map(|(_, array)| array),
        CollectionConversion::Hash if Gc::<ArrayObject>::from_value(input).is_some_and(|array| array.len() == 0) => create_hash(),
        _ => conversion_error(env, input, target_name, ConversionError::Missing),
    }
}

fn nat_rust_kernel_convert_collection(env: crate::env::EnvRef, input: Value, conversion: CollectionConversion) -> RubyResult<Value> {
    convert_collection(env, input, conversion)
}

fn raise_system_exit(env: crate::env::EnvRef, arguments: &[Value]) -> RubyResult<Value> {
    let class = top_level_constant(env, c"SystemExit")?;
    let exception = send_with_arguments(env, class, c"new", arguments)?;
    crate::env::raise_exception(env, exception)
}

fn kernel_exit(env: crate::env::EnvRef, status: Option<Value>) -> RubyResult<Value> {
    let status = match status {
        None => Value::from_fixnum(0),
        Some(status) if status.is_boolean() => status,
        Some(status) => coerce_value(env, status, ValueConversion::Integer)?,
    };
    let message = crate::format_start(c"exit")?;
    raise_system_exit(env, &[status, message])
}

fn kernel_abort(env: crate::env::EnvRef, message: Option<Value>) -> RubyResult<Value> {
    let status = Value::from_fixnum(1);
    let Some(message) = message else {
        return kernel_exit(env, Some(status));
    };
    let message = coerce_value(env, message, ValueConversion::String)?;
    let class = top_level_constant(env, c"SystemExit")?;
    let exception = send_with_arguments(env, class, c"new", &[status, message])?;
    let stderr = read_global(env, c"$stderr")?;
    send_with_arguments(env, stderr, c"puts", &[message])?;
    crate::env::raise_exception(env, exception)
}

// Keep these tags in sync with kernel_module.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native binding selects the operation.
pub(crate) enum KernelExit {
    Exit,
    ExitBang,
    Abort,
}

pub(crate) fn nat_rust_kernel_exit(
    env: crate::env::EnvRef,
    operation: KernelExit,
    argument: Value,
    has_argument: bool,
) -> RubyResult<Value> {
    let argument = has_argument.then_some(argument);
    let outcome = match operation {
        KernelExit::Exit => kernel_exit(env, argument),
        KernelExit::ExitBang => read_global(env, c"$NAT_at_exit_handlers")
            .inspect(|_| crate::finalizer::clear())
            .and_then(|handlers| send_without_arguments(env, handlers, c"clear"))
            .and_then(|_| kernel_exit(env, argument)),
        KernelExit::Abort => kernel_abort(env, argument),
    };
    outcome
}

fn push_element(array: Value, value: Value) -> RubyResult<()> {
    crate::array_object::collect_array_element(array, value);
    Ok(())
}

fn kernel_p(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let count = args.len();
    if count == 0 {
        return Ok(Value::NIL);
    }
    let stdout = read_global(env, c"$stdout")?;
    if count == 1 {
        let value = args.get(0);
        let inspected = send_without_arguments(env, value, c"inspect")?;
        send_with_arguments(env, stdout, c"puts", &[inspected])?;
        return Ok(value);
    }
    let (_, result) = Gc::<ArrayObject>::create(count)?;
    let (_, lines) = Gc::<ArrayObject>::create(count)?;
    let mut index = 0;
    while index < count {
        let value = args.get(index);
        push_element(result, value)?;
        let inspected = send_without_arguments(env, value, c"inspect")?;
        push_element(lines, inspected)?;
        index = index.wrapping_add(1);
    }
    let frame = Args::push_array(lines, false)?;
    send_frame(env, stdout, c"puts", &frame)?;
    Ok(result)
}

fn kernel_write(env: crate::env::EnvRef, args: crate::rust_method::MethodArgs, puts: bool) -> RubyResult<Value> {
    let stdout = read_global(env, c"$stdout")?;
    if puts {
        let frame = args.with_native(|args| Args::copy_window(args, None))?;
        return send_frame(env, stdout, c"puts", &frame);
    }
    if args.len() == 0 {
        let line = read_global(env, c"$_")?;
        return send_with_arguments(env, stdout, c"write", &[line]);
    }
    // NATFIXME: Kernel#print should call IO#print once that no longer crashes.
    let frame = args.with_native(|args| Args::copy_window(args, None))?;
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

pub(crate) fn nat_rust_kernel_output(
    env: crate::env::EnvRef,
    operation: KernelOutput,
    args: crate::rust_method::MethodArgs,
) -> RubyResult<Value> {
    let outcome = match operation {
        KernelOutput::P => kernel_p(env, args),
        KernelOutput::Print => kernel_write(env, args, false),
        KernelOutput::Puts => kernel_write(env, args, true),
    };
    outcome
}

fn kernel_extend(env: crate::env::EnvRef, receiver: Value, args: crate::rust_method::MethodArgs) -> RubyResult<Value> {
    let count = args.len();
    let mut index = 0;
    while index < count {
        let module = args.get(index);
        if crate::module_object::ModuleRef::from_value(module).is_some_and(|m| m.refined_target().is_some()) {
            return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"Cannot extend object with refinement")]);
        }
        if type_of(module) != MODULE {
            return conversion_error(env, module, c"Module", ConversionError::WrongType);
        }
        index = index.wrapping_add(1);
    }
    while index > 0 {
        index = index.wrapping_sub(1);
        let module = args.get(index);
        send_with_arguments(env, module, c"extend_object", &[receiver])?;
        if responds_to(env, module, c"extended")? {
            send_with_arguments(env, module, c"extended", &[receiver])?;
        }
    }
    Ok(receiver)
}

fn kernel_initialize_copy(env: crate::env::EnvRef, receiver: Value, source: Value) -> RubyResult<Value> {
    if receiver.to_bits() == source.to_bits() {
        return Ok(receiver);
    }
    assert_not_frozen(env, receiver)?;
    if value_class(receiver) != value_class(source) {
        return initialize_copy_class_error(env);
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

pub(crate) fn nat_rust_kernel_object_operation(
    env: crate::env::EnvRef,
    operation: KernelObjectOperation,
    receiver: Value,
    args: crate::rust_method::MethodArgs,
) -> RubyResult<Value> {
    let outcome = match operation {
        KernelObjectOperation::Class => {
            let class = value_class(receiver);
            Ok(if class.is_null() { Value::NIL } else { Value::from_bits(class as u64) })
        }
        KernelObjectOperation::Extend => kernel_extend(env, receiver, args),
        KernelObjectOperation::InitializeCopy => kernel_initialize_copy(env, receiver, args.get(0)),
    };
    outcome
}

use crate::process_module::{getrusage, ResourceUsage, TimeValue};

const RESOURCE_COUNTERS: [&CStr; 14] = [
    c"maxrss",
    c"ixrss",
    c"idrss",
    c"isrss",
    c"minflt",
    c"majflt",
    c"nswap",
    c"inblock",
    c"oublock",
    c"msgsnd",
    c"msgrcv",
    c"nsignals",
    c"nvcsw",
    c"nivcsw",
];

// Natalie's process resource counters as a Hash, or nil if unavailable.
fn resource_usage(env: crate::env::EnvRef) -> RubyResult<Value> {
    let mut usage = ResourceUsage { user_time: TimeValue::ZERO, system_time: TimeValue::ZERO, counters: [0; 14] };
    if unsafe { getrusage(0, &mut usage) } != 0 {
        return Ok(Value::NIL);
    }
    let hash = create_hash()?;
    let mut index: usize = 0;
    while let (Some(name), Some(&count)) = (RESOURCE_COUNTERS.get(index), usage.counters.get(index)) {
        let key = crate::format_start(name)?;
        crate::hash_object::store_entry(env, hash, key, Value::from_fixnum(count as i64))?;
        index = index.wrapping_add(1);
    }
    Ok(hash)
}

// Kernel#sleep(seconds = nil): defers to a fiber scheduler when one applies,
// otherwise sleeps the thread. Integers, Floats, Rationals, and objects with
// divmod are accepted.
fn kernel_sleep(env: crate::env::EnvRef, length: Option<Value>) -> RubyResult<Value> {
    if crate::fiber_object::nat_rust_fiber_scheduler_is_relevant() {
        let scheduler = crate::fiber_object::nat_rust_fiber_scheduler();
        return match length {
            Some(length) => send_with_arguments(env, scheduler, c"kernel_sleep", &[length]),
            None => send_with_arguments(env, scheduler, c"kernel_sleep", &[]),
        };
    }
    let Some(length) = length.filter(|length| !length.is_nil()) else {
        return crate::thread_object::sleep(env, -1.0);
    };
    let is_a = |class: &CStr| -> RubyResult<bool> {
        let class = crate::top_level_constant(env, class)?;
        Ok(send_with_arguments(env, length, c"is_a?", &[class])?.is_truthy())
    };
    let seconds = if crate::object::is_integer(length) || is_a(c"Float")? || is_a(c"Rational")? {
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
        return crate::env::raise_exception(env, exception);
    };
    if seconds < 0.0 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"time interval must not be negative");
    }
    crate::thread_object::sleep(env, seconds)
}

// Kernel#__dir__: the directory of the calling file, or "." under -e.
fn kernel_dir(env: crate::env::EnvRef) -> RubyResult<Value> {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let (file, _) = crate::env::env_file_line(env);
    if file.is_null() {
        return crate::integer_methods::integer_error(env, c"RuntimeError", c"could not get current directory");
    }
    let length = unsafe { strlen(file) };
    let bytes = file.cast::<u8>();
    if length == 2 && unsafe { bytes.read() == b'-' && bytes.wrapping_add(1).read() == b'e' } {
        return crate::format_start(c".");
    }
    let relative = unsafe { crate::string_object::string_from_bytes(bytes, length, crate::string_object::utf8_encoding()) }?;
    let absolute = crate::file_object::nat_rust_file_expand_path_operation(env, relative, Value::NIL)?;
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

fn kernel_outcome(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

// The `exception:` keyword of Integer(), Float(), Rational(), and Complex():
// true unless given, and only true or false.
fn exception_option(env: crate::env::EnvRef, keywords: &crate::rust_method::Keywords) -> RubyResult<bool> {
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
    crate::env::raise_exception(env, exception)
}

type NumericPair = unsafe extern "C" fn(crate::env::EnvRef, Value, Value, bool, bool, &mut u64) -> Status;

fn numeric_pair(
    env: crate::env::EnvRef,
    args: &crate::rust_method::MethodArgs,
    keywords: &crate::rust_method::Keywords,
    convert: NumericPair,
) -> RubyResult<Value> {
    let raise = exception_option(env, keywords)?;
    let has_second = args.len() > 1;
    let second = if has_second { args.get(1) } else { Value::NIL };
    kernel_outcome(|payload| unsafe { convert(env, args.get(0), second, has_second, raise, payload) })
}

fn exit_method(env: crate::env::EnvRef, args: &crate::rust_method::MethodArgs, operation: KernelExit) -> RubyResult<Value> {
    let has_argument = args.len() > 0;
    let argument = if has_argument { args.get(0) } else { Value::NIL };
    nat_rust_kernel_exit(env, operation, argument, has_argument)
}

fn object_operation(
    env: crate::env::EnvRef,
    receiver: Value,
    args: &crate::rust_method::MethodArgs,
    operation: KernelObjectOperation,
) -> RubyResult<Value> {
    nat_rust_kernel_object_operation(env, operation, receiver, *args)
}

crate::rust_method::rust_method!(nat_rust_kernel_complex_method, |env, _, args, keywords, _| numeric_pair(
    env,
    &args,
    &keywords,
    nat_rust_kernel_complex
));
crate::rust_method::rust_method!(nat_rust_kernel_integer_method, |env, _, args, keywords, _| numeric_pair(
    env,
    &args,
    &keywords,
    nat_rust_kernel_integer
));
crate::rust_method::rust_method!(nat_rust_kernel_rational_method, |env, _, args, keywords, _| numeric_pair(
    env,
    &args,
    &keywords,
    nat_rust_kernel_rational
));
crate::rust_method::rust_method!(nat_rust_kernel_float_method, |env, _, args, keywords, _| {
    let raise = exception_option(env, &keywords)?;
    nat_rust_kernel_float(env, args.get(0), raise)
});
crate::rust_method::rust_method!(nat_rust_kernel_array_method, |env, _, args, _, _| {
    nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::Array)
});
crate::rust_method::rust_method!(nat_rust_kernel_hash_method, |env, _, args, _, _| {
    nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::Hash)
});
crate::rust_method::rust_method!(nat_rust_kernel_string_method, |env, _, args, _, _| {
    nat_rust_kernel_convert_collection(env, args.get(0), CollectionConversion::String)
});
crate::rust_method::rust_method!(nat_rust_kernel_p, |env, _, args, _, _| { nat_rust_kernel_output(env, KernelOutput::P, args) });
crate::rust_method::rust_method!(nat_rust_kernel_print, |env, _, args, _, _| { nat_rust_kernel_output(env, KernelOutput::Print, args) });
crate::rust_method::rust_method!(nat_rust_kernel_puts, |env, _, args, _, _| { nat_rust_kernel_output(env, KernelOutput::Puts, args) });
crate::rust_method::rust_method!(nat_rust_kernel_abort, |env, _, args, _, _| exit_method(env, &args, KernelExit::Abort));
crate::rust_method::rust_method!(nat_rust_kernel_exit_method, |env, _, args, _, _| exit_method(env, &args, KernelExit::Exit));
crate::rust_method::rust_method!(nat_rust_kernel_exit_bang, |env, _, args, _, _| exit_method(env, &args, KernelExit::ExitBang));
crate::rust_method::rust_method!(nat_rust_kernel_tap_method, |env, receiver, _, _, block| {
    kernel_outcome(|payload| nat_rust_kernel_tap(env, receiver, block, payload))
});
crate::rust_method::rust_method!(nat_rust_kernel_loop_method, |env, receiver, _, _, block| {
    kernel_outcome(|payload| nat_rust_kernel_loop(env, receiver, block, payload))
});
crate::rust_method::rust_method!(nat_rust_kernel_class, |env, receiver, args, _, _| object_operation(
    env,
    receiver,
    &args,
    KernelObjectOperation::Class
));
crate::rust_method::rust_method!(nat_rust_kernel_extend, |env, receiver, args, _, _| object_operation(
    env,
    receiver,
    &args,
    KernelObjectOperation::Extend
));
crate::rust_method::rust_method!(nat_rust_kernel_initialize_copy, |env, receiver, args, _, _| {
    object_operation(env, receiver, &args, KernelObjectOperation::InitializeCopy)
});

fn ivar_method(
    env: crate::env::EnvRef,
    receiver: Value,
    args: &crate::rust_method::MethodArgs,
    operation: crate::instance_variables::IvarOperation,
) -> RubyResult<Value> {
    let name = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    crate::instance_variables::nat_rust_reflect_ivar(env, receiver, name, value, operation)
}

crate::rust_method::rust_method!(nat_rust_kernel_throw_method, |env, _, args, _, _| {
    let value = if args.len() > 1 { args.get(1) } else { Value::NIL };
    nat_rust_kernel_throw(env, args.get(0), value)
});
crate::rust_method::rust_method!(nat_rust_kernel_raise_method, |env, _, args, _, _| {
    args.with_native(|frame| nat_rust_kernel_raise(env, frame))
});
crate::rust_method::rust_method!(nat_rust_kernel_dup, |env, receiver, _, _, _| { crate::object::nat_rust_object_dup(env, receiver) });
crate::rust_method::rust_method!(nat_rust_kernel_send, |env, receiver, args, _, block| {
    args.with_native(|frame| kernel_outcome(|payload| nat_rust_dynamic_send(env, receiver, frame, block.cell(), false, payload)))
});
crate::rust_method::rust_method!(nat_rust_kernel_public_send, |env, receiver, args, _, block| {
    args.with_native(|frame| kernel_outcome(|payload| nat_rust_dynamic_send(env, receiver, frame, block.cell(), true, payload)))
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
    Ok(Value::from_bool(crate::object::value_is_frozen(object)))
});
crate::rust_method::rust_method!(nat_rust_kernel_freeze, |_, object, _, _, _| {
    if !crate::object::value_is_frozen(object) {
        crate::object::nat_rust_freeze_value(object);
    }
    Ok(object)
});
crate::rust_method::rust_method!(nat_rust_kernel_block_given_p, |_, _, _, _, block| Ok(Value::from_bool(!block.is_null())));
crate::rust_method::rust_method!(nat_rust_basic_object_equal_p, |_, object, args, _, _| {
    let mut detail = 0;
    let status = crate::throw_catch_exception::nat_rust_catch_tags_equal(object, args.get(0), &mut detail);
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
    text.push(b'0')?;
    text.push(b'x')?;
    while count > 0 {
        count = count.wrapping_sub(1);
        text.push(digits.get(count).copied().unwrap_or(b'0'))?;
    }
    crate::string_object::string_from_slice(&text[..], crate::encoding::nat_rust_ascii_encoding())
}

pub(crate) fn default_inspect(env: crate::env::EnvRef, object: Value) -> RubyResult<Value> {
    let object_type = crate::object::type_of(object);
    if object_type == crate::object::MODULE || object_type == crate::object::CLASS {
        let name = crate::send_with_arguments(env, object, c"name", &[])?;
        if !name.is_nil() {
            return Ok(name);
        }
    }
    let class_name = crate::module_object::nat_rust_module_inspect_string(crate::object::real_class(object))?;
    let text = crate::format_start(c"#<")?;
    crate::send_with_arguments(env, text, c"<<", &[class_name])?;
    crate::send_with_arguments(env, text, c"<<", &[crate::format_start(c":")?])?;
    crate::send_with_arguments(env, text, c"<<", &[hex_text(object.to_bits())?])?;
    crate::send_with_arguments(env, text, c"<<", &[crate::format_start(c">")?])?;
    Ok(text)
}

pub(crate) fn djb2(bytes: &[u8]) -> u32 {
    let mut hash: u64 = 5381;
    for &byte in bytes {
        hash = (hash << 5).wrapping_add(hash).wrapping_add(byte as i8 as i64 as u64);
    }
    hash as u32
}

crate::rust_method::rust_method!(nat_rust_kernel_object_id, |_, object, _, _, _| {
    let bits = object.to_bits() as i64;
    crate::integer_methods::box_integer_magnitude(bits.unsigned_abs(), bits < 0)
});
crate::rust_method::rust_method!(nat_rust_kernel_is_a, |env, object, args, _, _| {
    let module = args.get(0);
    let module_type = crate::object::type_of(module);
    if module_type != crate::object::MODULE && module_type != crate::object::CLASS {
        return crate::integer_methods::integer_error(env, c"TypeError", c"class or module required");
    }
    Ok(Value::from_bool(crate::object::value_is_a(object, module)))
});
crate::rust_method::rust_method!(nat_rust_kernel_inspect, |env, object, _, _, _| default_inspect(env, object));
// Hash uses these built-in digests directly, as MRI does in any_hash.
// Return a signed fixnum so an explicit call to #hash produces the same key.
pub(crate) fn builtin_hash(object: Value) -> Option<i64> {
    use crate::object::{type_of, FLOAT, INTEGER, STRING, SYMBOL};
    let bits = match type_of(object) {
        STRING => return crate::string_object::string_hash(object),
        SYMBOL => object.to_bits(),
        INTEGER if object.as_fixnum().is_some() => object.to_bits(),
        INTEGER => {
            let (limbs, negative) = crate::bignum::limbs(&object);
            limbs.iter().fold(negative as u64, |digest, &word| digest.rotate_left(13) ^ u64::from(word))
        }
        FLOAT => {
            let value = crate::float_object::float_operand(object)?;
            if value == 0.0 {
                0
            } else {
                value.to_bits()
            }
        }
        _ if object.is_nil() || object.is_boolean() => object.to_bits(),
        _ => return None,
    };
    Some(crate::value::identity_hash(bits) as i64 >> 1)
}

crate::rust_method::rust_method!(nat_rust_kernel_hash, |env, object, _, _, _| {
    if let Some(hash) = builtin_hash(object) {
        return Ok(Value::from_fixnum(hash));
    }
    // Thread#inspect includes the current status, which changes while
    // the thread is a Hash key. Use its stable identity like Object#hash.
    if matches!(crate::object::type_of(object), crate::object::OBJECT | crate::object::THREAD) {
        return Ok(Value::from_fixnum(crate::value::identity_hash(object.to_bits()) as i64 >> 1));
    }
    let text = crate::send_with_arguments(env, object, c"inspect", &[])?;
    let pointer = text.to_bits() as *mut c_void;
    let digest = crate::string_object::with_string_bytes(pointer, djb2);
    Ok(Value::from_fixnum(digest as i64))
});

crate::rust_method::rust_method!(nat_rust_kernel_gets, |env, _, _, _, _| {
    let input = crate::read_global(env, c"$stdin")?;
    crate::send_with_arguments(env, input, c"gets", &[])
});
crate::rust_method::rust_method!(nat_rust_kernel_get_usage_method, |env, _, _, _, _| resource_usage(env));
crate::rust_method::rust_method!(nat_rust_kernel_spawn, |env, _, args, _, _| crate::process_module::spawn(env, args));

crate::rust_method::rust_method!(nat_rust_kernel_proc, |env, _, _, _, block| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"tried to create Proc object without a block");
    }
    crate::proc_object::proc_from_block(block.cell(), false)
});
crate::rust_method::rust_method!(nat_rust_kernel_lambda, |env, _, _, _, block| {
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"tried to create Proc object without a block");
    }
    crate::proc_object::proc_from_block(block.cell(), true)
});
crate::rust_method::rust_method!(nat_rust_kernel_at_exit, |env, _, _, _, block| {
    let handlers = crate::read_global(env, c"$NAT_at_exit_handlers")?;
    if block.is_null() {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"called without a block");
    }
    let proc = crate::proc_object::proc_from_block(block.cell(), false)?;
    crate::send_with_arguments(env, handlers, c"push", &[proc])?;
    Ok(proc)
});

crate::rust_method::rust_method!(nat_rust_kernel_define_singleton_method, |env, object, args, _, block| {
    let has_source = args.len() == 2;
    let source = if has_source { args.get(1) } else { Value::NIL };
    nat_rust_define_singleton_method(env, object, args.get(0), source, has_source, block.cell())
});

fn method_list(env: crate::env::EnvRef, object: Value, recur: Option<Value>, mask: u8) -> RubyResult<Value> {
    use crate::module_object::collect_names;
    match crate::object::existing_singleton_class(object) {
        Some(singleton) => collect_names(env, singleton, true, mask),
        None => collect_names(env, crate::object::real_class(object), recur.map_or(true, |value| value.is_truthy()), mask),
    }
}

fn first_argument(args: &crate::rust_method::MethodArgs) -> Option<Value> {
    if args.len() > 0 {
        Some(args.get(0))
    } else {
        None
    }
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
        None => Ok(Gc::<ArrayObject>::create(0)?.1),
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
    let recur = if args.len() > 0 { args.get(0).is_truthy() } else { true };
    let (result_handle, result) = Gc::<ArrayObject>::create(0)?;
    let Some(singleton) = crate::object::existing_singleton_class(object) else { return Ok(result) };
    let mut class = crate::module_object::ModuleRef::expect(singleton);
    loop {
        {
            let names: alloc::vec::Vec<Value> = {
                let lock = crate::gc::GcLock::new();
                class.with_methods(&lock, |table| {
                    table
                        .into_iter()
                        .flat_map(|table| table.entries())
                        .filter(|entry| matches!(entry.value.visibility, 1 | 2))
                        .map(|entry| Value::from_bits(entry.name as u64))
                        .collect()
                })
            };
            for name in names {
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
                    result_handle.push(name);
                }
            }
        }
        if !recur {
            break;
        }
        let Some(next) = class.next_ancestor() else { break };
        if !(next.is_iclass() || crate::module_object::nat_rust_cvar_singleton_scope(next.as_void())) {
            break;
        }
        class = next;
    }
    Ok(result)
});

fn caller_method_name(env: crate::env::EnvRef, original: bool) -> RubyResult<Value> {
    let Some(method) = crate::env::nat_rust_env_current_method(crate::env::caller_environment(env)) else {
        return Ok(Value::NIL);
    };
    let name = crate::method::nat_rust_method_text(method, u8::from(original))?;
    crate::send_with_arguments(env, name, c"to_sym", &[])
}

crate::rust_method::rust_method!(nat_rust_kernel_callee, |env, _, _, _, _| caller_method_name(env, false));
crate::rust_method::rust_method!(nat_rust_kernel_method_name, |env, _, _, _, _| caller_method_name(env, true));
crate::rust_method::rust_method!(nat_rust_kernel_global_variables, |_, _, _, _, _| { crate::global_env::list_globals() });

crate::rust_method::rust_method!(nat_rust_kernel_binding, |env, receiver, _, _, _| {
    crate::env::new_binding(crate::env::caller_or_self(env), receiver)
});

crate::rust_method::rust_method!(nat_rust_kernel_eval, |env, receiver, args, _, _| {
    let binding = if args.len() < 2 || args.get(1).is_nil() {
        crate::env::new_binding(crate::env::caller_or_self(env), receiver)?
    } else {
        let binding = args.get(1);
        if !crate::env::is_binding(binding) {
            return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"wrong argument type (expected binding)")]);
        }
        binding
    };
    let mut argv = [args.get(0), Value::NIL, Value::NIL];
    if args.len() >= 3 {
        argv[1] = args.get(2);
    }
    if args.len() == 4 {
        argv[2] = args.get(3);
    }
    crate::send_with_arguments(env, binding, c"eval", &argv[..args.len().saturating_sub(1).max(1)])
});

fn complex_conversion_error_status(
    env: crate::env::EnvRef,
    error: ComplexConversionError,
    input: Value,
    converted: Value,
) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        ComplexConversionError::NilArgument => raise(env, c"TypeError", &[Part::Text(b"can't convert nil into Complex")]),
        ComplexConversionError::NonReal => raise(env, c"TypeError", &[Part::Text(b"not a real")]),
        ComplexConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Complex")])
        }
        ComplexConversionError::InvalidConversion => {
            let parts = [
                Part::Text(b"can't convert "),
                Part::ClassOf(input),
                Part::Text(b" to Complex ("),
                Part::ClassOf(input),
                Part::Text(b"#to_c gives "),
                Part::ClassOf(converted),
                Part::Text(b")"),
            ];
            raise(env, c"TypeError", &parts)
        }
    };
    outcome
}

fn rational_conversion_error_status(
    env: crate::env::EnvRef,
    error: RationalConversionError,
    input: Value,
    converted: Value,
) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RationalConversionError::NilArgument => raise(env, c"TypeError", &[Part::Text(b"can't convert nil into Rational")]),
        RationalConversionError::NotInteger => raise(env, c"TypeError", &[Part::Text(b"not an integer")]),
        RationalConversionError::NoConversion => {
            raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Rational")])
        }
        RationalConversionError::InvalidConversion => {
            let parts = [
                Part::Text(b"can't convert "),
                Part::ClassOf(input),
                Part::Text(b" to Rational ("),
                Part::ClassOf(input),
                Part::Text(b"#to_r gives "),
                Part::ClassOf(converted),
                Part::Text(b")"),
            ];
            raise(env, c"TypeError", &parts)
        }
    };
    outcome
}

fn float_conversion_error(env: crate::env::EnvRef, input: Value, converted: Value, invalid_result: bool) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = if invalid_result {
        let parts = [
            Part::Text(b"can't convert "),
            Part::ClassOf(input),
            Part::Text(b" to Float ("),
            Part::ClassOf(input),
            Part::Text(b"#to_f gives "),
            Part::ClassOf(converted),
            Part::Text(b")"),
        ];
        raise(env, c"TypeError", &parts)
    } else {
        raise(env, c"TypeError", &[Part::Text(b"can't convert "), Part::Describe(input), Part::Text(b" into Float")])
    };
    outcome
}

fn initialize_copy_class_error(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"initialize_copy should take same class object")]);
    outcome
}

fn singleton_method_body_error(env: crate::env::EnvRef, source: Value, supplied: bool) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = if supplied {
        let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(source), Part::Text(b" (expected Proc/Method/UnboundMethod)")];
        raise(env, c"TypeError", &parts)
    } else {
        raise(env, c"ArgumentError", &[Part::Text(b"called without a block")])
    };
    outcome
}

fn tap_missing_block(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"LocalJumpError", &[Part::Text(b"no block given (yield)")]);
    outcome
}

extern "C" fn infinite_size_block(_: crate::env::EnvRef, _: Value, _: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(crate::float_object::box_float(f64::INFINITY), payload)
}

// The exception for Kernel#raise: takes cause: out of the keywords, checks
// the remaining argument count, and builds the exception from the rest.
/// # Safety
///
/// `args` must be a live C++ Args.
pub(crate) unsafe fn nat_rust_create_exception_for_raise(
    env: crate::env::EnvRef,
    args: &crate::args::NativeArgs,
    current: *mut c_void,
) -> RubyResult<(Value, Option<Value>)> {
    let (_, length, has_keywords) = args.window();
    let mut count = length;
    let mut kwargs = Value::NIL;
    if has_keywords && length > 0 {
        let last = args.value(length.wrapping_sub(1));
        if crate::object::type_of(last) == crate::object::HASH {
            kwargs = last;
            count = length.wrapping_sub(1);
        }
    }
    let outcome = (|| {
        let mut cause = None;
        if !kwargs.is_nil() {
            let key = crate::value::intern_method_name(c"cause")?;
            if let Some(value) = crate::hash_object::table_lookup(env, kwargs, key, false)? {
                cause = Some(value);
                send_with_arguments(env, kwargs, c"delete", &[key])?;
            }
        }
        crate::args::check_positional_argc(env, count, 0, 3)?;
        let empty = kwargs.is_nil() || send_with_arguments(env, kwargs, c"empty?", &[])?.is_truthy();
        let keywords = if empty { core::ptr::null_mut() } else { kwargs.to_bits() as *mut c_void };
        let exception = unsafe {
            crate::exception_object::nat_rust_exception_for_raise(
                env,
                crate::rust_method::MethodArgs::new(args),
                count,
                keywords,
                cause,
                current,
            )
        }?;
        Ok((exception, cause))
    })();
    outcome
}

/// Shifts send's method name off the arguments, as a Symbol.
fn nat_rust_take_send_name(env: crate::env::EnvRef, args: &crate::args::NativeArgs) -> RubyResult<u64> {
    let outcome = (|| {
        let frame = args;
        let count = frame.count();
        crate::args::check_positional_argc(env, count, 1, usize::MAX)?;
        let first = crate::args::take_argument(&frame.cursor, true, true);
        crate::module_object::symbol_argument(env, first).map(|symbol| symbol.to_bits())
    })();
    outcome
}
