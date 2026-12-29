use crate::object::Gc;
use crate::{
    env::current_exception,
    format_append, format_start, nat_rust_visit_cell, nat_rust_visit_value,
    object::{clone_object, type_of, value_class, EXCEPTION},
    read_outcome, send_operation, send_without_arguments,
    value::{conversion_error, ConversionError},
    write_value_outcome, ArrayObject, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

#[repr(u8)]
#[allow(dead_code)] // Variants are returned by the native type query.
enum RaiseInput {
    Other,
    Class,
    Exception,
    String,
}

enum RaiseError {
    OnlyCause,
    ExpectedClassOrObject,
    ExpectedException,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct ExceptionData {
    message: Value,
    backtrace: Option<crate::backtrace::BacktraceRef>,
    backtrace_value: *mut c_void,
    backtrace_locations: *mut c_void,
    cause: Value,
}

// Use the Ruby false bit pattern to represent an absent cause.
const UNSET_CAUSE: Value = Value::from_bits(0);

const _: () = assert!(core::mem::size_of::<ExceptionData>() == 40);
const _: () = assert!(core::mem::align_of::<ExceptionData>() == 8);

#[repr(C)]
struct ExceptionObject {
    base: crate::object::RObject,
    data: ExceptionData,
}

const _: () = assert!(core::mem::offset_of!(ExceptionObject, data) == 48);
const _: () = assert!(core::mem::size_of::<ExceptionObject>() == 88);

unsafe impl crate::object::ObjectType for ExceptionObject {
    const TYPE: c_int = crate::object::EXCEPTION;
}

impl Gc<ExceptionObject> {
    fn data(&self) -> *mut ExceptionData {
        unsafe { core::ptr::addr_of_mut!((*self.as_ptr()).data) }
    }

    fn message(&self) -> Value {
        unsafe { (*self.data()).message }
    }

    fn set_message(&self, message: Value) {
        unsafe { (*self.data()).message = message };
    }

    fn cause(&self) -> Value {
        let cause = unsafe { (*self.data()).cause };
        if cause.to_bits() == UNSET_CAUSE.to_bits() {
            Value::NIL
        } else {
            cause
        }
    }

    fn set_cause(&self, cause: Value) {
        unsafe { (*self.data()).cause = cause };
    }
}

/// The data of an Exception.
fn exception_data(exception: *const c_void) -> *const ExceptionData {
    let Some(object) =
        crate::object::Gc::<ExceptionObject>::from_value_of_types(Value::from_bits(exception as u64), &[crate::object::EXCEPTION])
    else {
        crate::abort()
    };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).data) as *const ExceptionData }
}

pub(crate) fn allocate_exception(klass: *mut c_void, message: Value) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::EXCEPTION, core::mem::size_of::<ExceptionObject>())?;
    unsafe { exception_data(cell.cast()).cast_mut().write(ExceptionData::new(message)) };
    Ok(Value::from_bits(cell as u64))
}

/// Exception.allocate.
pub(crate) fn construct_exception(klass: Value) -> RubyResult<Value> {
    allocate_exception(klass.to_bits() as *mut c_void, Value::NIL)
}

/// A copy of an exception, for dup and clone.
pub(crate) fn copy_exception(_: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let source_object = source.to_bits() as *const c_void;
    let source_data = exception_data(source_object);
    let copy = allocate_exception(core::ptr::null_mut(), Value::NIL)?;
    let copy_object = copy.to_bits() as *const c_void;
    unsafe {
        crate::object::copy_object_header(Value::from_bits(copy_object as u64), Value::from_bits(source_object as u64));
        exception_data(copy_object).cast_mut().write(*source_data);
    }
    Ok(copy)
}

/// # Safety
///
/// `object` is a live Exception cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    unsafe { nat_rust_trace_exception_data(exception_data(object), visitor) }
}

impl ExceptionData {
    fn new(message: Value) -> Self {
        Self { message, backtrace: None, backtrace_value: null_mut(), backtrace_locations: null_mut(), cause: UNSET_CAUSE }
    }
}

/// # Safety
///
/// The environment, arguments, and supplied Ruby objects must stay live across
/// callbacks. The positional count must match the native Args. The keyword hash
/// is null when no keywords remain after removing cause.
pub(crate) unsafe fn nat_rust_exception_for_raise(
    env: crate::env::EnvRef,
    args: crate::rust_method::MethodArgs,
    count: usize,
    keywords: *mut c_void,
    cause: Option<Value>,
    current: *mut c_void,
) -> RubyResult<Value> {
    let exception = (|| {
        let mut result = 0;
        let argument = |index| (index < count).then(|| args.get(index));
        let error = |error| raise_argument_error(env, error);
        let default_class = || nat_rust_raise_default_class(env);

        let given = argument(0);
        let mut message = argument(1);
        let backtrace = argument(2);
        if !keywords.is_null() {
            if message.is_none() {
                message = Some(Value::from_bits(keywords as u64));
            } else {
                let status = { nat_rust_raise_check_keywords(env, keywords, &mut result) };
                read_outcome(status, result)?;
            }
        }
        if given.is_none() && message.is_none() && cause.is_some() {
            return error(RaiseError::OnlyCause);
        }
        let mut receiver = if let Some(value) = given {
            if matches!(nat_rust_raise_input(value), RaiseInput::Class) {
                if message.is_none() {
                    return nat_rust_raise_new(env, value, Value::NIL, false, true);
                }
                value
            } else {
                nat_rust_raise_convert(env, value, message.unwrap_or(Value::NIL), message.is_some())?
            }
        } else if !current.is_null() {
            Value::from_bits(current as u64)
        } else {
            let class = default_class()?;
            message = Some(crate::string_from_cstr(c"", false)?);
            class
        };

        let mut kind = nat_rust_raise_input(receiver);
        if message.is_none() {
            match kind {
                RaiseInput::String => {
                    message = Some(receiver);
                    receiver = default_class()?;
                    kind = nat_rust_raise_input(receiver);
                }
                RaiseInput::Exception => return Ok(receiver),
                RaiseInput::Class => {}
                RaiseInput::Other => return error(RaiseError::ExpectedClassOrObject),
            }
        }

        let exception = match kind {
            RaiseInput::Class => {
                let created = nat_rust_raise_new(env, receiver, message.unwrap_or(Value::NIL), message.is_some(), false)?;
                if !matches!(nat_rust_raise_input(created), RaiseInput::Exception) {
                    return error(RaiseError::ExpectedException);
                }
                created
            }
            RaiseInput::Exception => receiver,
            _ => return error(RaiseError::ExpectedClassOrObject),
        };

        let object = exception.to_bits() as *mut c_void;
        if let Some(backtrace) = backtrace {
            let status = unsafe { nat_rust_exception_set_backtrace(env, object, backtrace, &mut result) };
            read_outcome(status, result)?;
        }
        Ok(exception)
    })()?;
    if cause.is_some_and(|cause| !cause.is_nil() && !matches!(nat_rust_raise_input(cause), RaiseInput::Exception)) {
        return raise_argument_error(env, RaiseError::ExpectedException);
    }
    Ok(exception)
}

fn match_exception(env: crate::env::EnvRef, exception: *mut c_void, patterns: &Gc<ArrayObject>) -> RubyResult<bool> {
    let count = patterns.len();
    let mut index = 0;
    while index < count {
        let Some(pattern) = patterns.get(index) else { break };
        if crate::llvm_runtime::nat_rust_rescue_case_equal(env, pattern, Value::from_bits(exception as u64))?.is_truthy() {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

pub(crate) fn nat_rust_match_exception(env: crate::env::EnvRef, exception: *mut c_void, patterns: Value) -> RubyResult<Value> {
    let result = Gc::<ArrayObject>::from_value(patterns).map_or(Ok(false), |patterns| match_exception(env, exception, &patterns));
    result.map(Value::from_bool)
}

/// # Safety
///
/// The native caller keeps the frame and writable exception live across
/// backtrace capture and supplies valid outcome slots.
pub(crate) unsafe fn nat_rust_prepare_exception(
    env: crate::env::EnvRef,
    exception: *mut c_void,
    cause: Option<Value>,
    payload: &mut u64,
) -> Status {
    let data = exception_data(exception).cast_mut();
    if unsafe { (*data).backtrace.is_none() } {
        match crate::backtrace::capture_backtrace(env) {
            Ok(backtrace) => unsafe { (*data).backtrace = Some(backtrace) },
            Err(exit) => return crate::write_outcome(Err(exit), payload),
        }
    }
    match cause {
        Some(cause) if !cause.is_nil() && cause.to_bits() != exception as u64 => unsafe { (*data).cause = cause },
        None if unsafe { (*data).cause.to_bits() == UNSET_CAUSE.to_bits() } => {
            let cause = current_exception(env);
            if !cause.is_null() && cause != exception {
                unsafe { (*data).cause = Value::from_bits(cause as u64) };
            }
        }
        _ => {}
    }
    Status::Ok
}

/// # Safety
///
/// The receiver must stay live and writable across allocation.
pub(crate) unsafe fn exception_backtrace(exception: *mut c_void, locations: bool) -> RubyResult<Value> {
    let data = exception_data(exception).cast_mut();
    let cache = if locations { unsafe { &raw mut (*data).backtrace_locations } } else { unsafe { &raw mut (*data).backtrace_value } };
    let cached = unsafe { *cache };
    if !cached.is_null() {
        return Ok(Value::from_bits(cached as u64));
    }
    let Some(backtrace) = (unsafe { (*data).backtrace }) else {
        return Ok(Value::NIL);
    };

    let result = crate::backtrace::render(backtrace, locations)?;
    unsafe { *cache = result.to_bits() as *mut c_void };
    Ok(result)
}

/// # Safety
///
/// The environment, receiver, and value must stay live across allocation.
/// The receiver must be writable and the outcome slots valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_set_backtrace(
    env: crate::env::EnvRef,
    exception: *mut c_void,
    value: Value,
    payload: &mut u64,
) -> Status {
    let data = exception_data(exception).cast_mut();
    if value.is_nil() {
        unsafe {
            (*data).backtrace_value = null_mut();
            *payload = value.to_bits();
        }
        return Status::Ok;
    }

    let replacement = if let Some(array) = Gc::<ArrayObject>::from_value(value) {
        // An Array of locations, as from backtrace_locations, sets both
        // views. Otherwise every element must be a String.
        let locations = array.len() > 0 && {
            let mut index = 0;
            let mut all = true;
            while let Some(element) = array.get(index) {
                all &= crate::object::is_backtrace_location(element);
                index = index.wrapping_add(1);
            }
            all
        };
        if locations {
            let outcome = (|| {
                let (strings, list) = Gc::<ArrayObject>::create(array.len())?;
                let mut index = 0;
                while let Some(element) = Gc::<ArrayObject>::from_value(value).and_then(|array| array.get(index)) {
                    let text = send_without_arguments(env, element, c"to_s")?;
                    crate::array_object::collect_array_element(list, text);
                    index = index.wrapping_add(1);
                }
                let _ = strings;
                Ok(list)
            })();
            return match outcome {
                Ok(list) => {
                    unsafe {
                        (*data).backtrace_value = list.to_bits() as *mut c_void;
                        (*data).backtrace_locations = value.to_bits() as *mut c_void;
                        *payload = value.to_bits();
                    }
                    Status::Ok
                }
                Err(error) => write_value_outcome(Err(error), payload),
            };
        }
        let mut index = 0;
        while let Some(element) = array.get(index) {
            if !crate::object::is_string(element) {
                return crate::write_value_outcome(exception_invalid_backtrace(env), payload);
            }
            index = index.wrapping_add(1);
        }
        value.to_bits()
    } else if crate::object::is_string(value) {
        let status = { crate::write_value_outcome(nat_rust_exception_wrap_backtrace_string(value), payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        *payload
    } else {
        return crate::write_value_outcome(exception_invalid_backtrace(env), payload);
    };
    unsafe {
        (*data).backtrace_value = replacement as *mut c_void;
        *payload = replacement;
    }
    Status::Ok
}

/// # Safety
///
/// The payload and visitor must be live and the outcome slots valid.
unsafe fn nat_rust_trace_exception_data(data: *const ExceptionData, visitor: *mut c_void) {
    let data = unsafe { &*data };
    unsafe {
        nat_rust_visit_value(visitor, data.message);
        nat_rust_visit_value(visitor, data.cause);
    }
    let mut children: &[*mut c_void] = &[crate::gc::cell_ptr(data.backtrace), data.backtrace_value, data.backtrace_locations];
    while let Some((&child, rest)) = children.split_first() {
        unsafe { nat_rust_visit_cell(visitor, child) };
        children = rest;
    }
}

#[repr(C)]
struct ExceptionClassName {
    named: bool,
    runtime_error: bool,
}

fn class_name(exception: Value) -> RubyResult<(Value, ExceptionClassName)> {
    let mut info = ExceptionClassName { named: false, runtime_error: false };
    Ok((nat_rust_exception_class_name(exception, &mut info)?, info))
}

fn expect_string(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if crate::object::is_string(value) {
        return Ok(value);
    }
    conversion_error(env, value, c"String", ConversionError::Implicit)
}

// Returns the byte length and whether the string contains a newline.
fn scan_string(string: Value) -> (usize, bool) {
    let pointer = string.to_bits() as *mut c_void;
    let bytes_copy = crate::string_object::string_to_vec(pointer);
    let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
    let mut index = 0;
    while index < length {
        if bytes[index] == b'\n' {
            return (length, true);
        }
        index = index.wrapping_add(1);
    }
    (length, false)
}

fn exception_to_s(env: crate::env::EnvRef, exception: Value) -> RubyResult<Value> {
    let message = raw_message(exception);
    if message.is_nil() {
        return class_name(exception).map(|(name, _)| name);
    }
    if crate::object::is_string(message) {
        return Ok(message);
    }
    let converted = send_without_arguments(env, message, c"to_s")?;
    if crate::object::is_string(converted) {
        return Ok(converted);
    }
    conversion_error(env, message, c"String", ConversionError::BadResult(c"to_s", converted))
}

fn exception_inspect(env: crate::env::EnvRef, exception: Value) -> RubyResult<Value> {
    let (name, _) = class_name(exception)?;
    let message = send_without_arguments(env, exception, c"to_s")?;
    let message = expect_string(env, message)?;
    let (length, multiline) = scan_string(message);
    if length == 0 {
        return Ok(name);
    }
    let shown = if multiline { name } else { message };
    let output = format_start(c"#<")?;
    format_append(output, name, c": ")?;
    format_append(output, shown, c">")?;
    Ok(output)
}

fn raw_backtrace(exception: Value) -> RubyResult<Value> {
    unsafe { exception_backtrace(exception.to_bits() as *mut c_void, false) }
}

fn raw_message(exception: Value) -> Value {
    Gc::<ExceptionObject>::from_value(exception).map_or(Value::NIL, |exception| exception.message())
}

fn exception_eq(env: crate::env::EnvRef, exception: Value, other: Value) -> RubyResult<Value> {
    if exception.to_bits() == other.to_bits() {
        return Ok(Value::from_bool(true));
    }
    if type_of(other) != EXCEPTION || value_class(exception) != value_class(other) {
        return Ok(Value::from_bool(false));
    }
    let message = raw_message(other);
    let backtrace = raw_backtrace(other)?;
    if !send_operation(env, raw_message(exception), c"==", message)?.is_truthy() {
        return Ok(Value::from_bool(false));
    }
    let own = raw_backtrace(exception)?;
    Ok(Value::from_bool(send_operation(env, own, c"==", backtrace)?.is_truthy()))
}

fn exception_detailed_message(env: crate::env::EnvRef, exception: Value, highlight: bool) -> RubyResult<Value> {
    let message = send_without_arguments(env, exception, c"message")?;
    let message = expect_string(env, message)?;
    let (name, info) = class_name(exception)?;
    let bytes = crate::string_object::string_to_vec(message.to_bits() as *mut c_void);
    if bytes.is_empty() {
        let text = if info.runtime_error { format_start(c"unhandled exception")? } else { name };
        if !highlight {
            return Ok(text);
        }
        let output = format_start(c"\x1b[1;4m")?;
        format_append(output, text, c"\x1b[m")?;
        return Ok(output);
    }
    if !info.named {
        return Ok(message);
    }
    let (open, close) = if highlight { (c"\x1b[1m", c"\x1b[m\x1b[1m)\x1b[m") } else { (c"", c")") };
    let output = format_start(open)?;
    let mut lines = bytes.splitn(2, |byte| *byte == b'\n');
    let first = lines.next().unwrap_or_default();
    let separator: &[u8] = if highlight { b" (\x1b[1;4m" } else { b" (" };
    crate::append_parts(output, first, Value::NIL, separator)?;
    format_append(output, name, close)?;
    if let Some(rest) = lines.next().filter(|rest| !rest.is_empty()) {
        let string = output.to_bits() as *mut c_void;
        for line in rest.split(|byte| *byte == b'\n') {
            let bold = highlight && !line.is_empty();
            crate::string_object::append_slice(string, if bold { b"\n\x1b[1m" } else { b"\n" })?;
            crate::string_object::append_slice(string, line)?;
            if bold {
                crate::string_object::append_slice(string, b"\x1b[m")?;
            }
        }
    }
    Ok(output)
}

pub(crate) enum ExceptionMessage {
    ToS,
    Message,
    Inspect,
    Equal,
    Detailed,
    HighlightedDetail,
}

pub(crate) fn exception_message(
    env: crate::env::EnvRef,
    exception: Value,
    operation: ExceptionMessage,
    argument: Value,
) -> RubyResult<Value> {
    match operation {
        ExceptionMessage::ToS => exception_to_s(env, exception),
        ExceptionMessage::Message => send_without_arguments(env, exception, c"to_s"),
        ExceptionMessage::Inspect => exception_inspect(env, exception),
        ExceptionMessage::Equal => exception_eq(env, exception, argument),
        ExceptionMessage::Detailed => exception_detailed_message(env, exception, false),
        ExceptionMessage::HighlightedDetail => exception_detailed_message(env, exception, true),
    }
}

fn exception_with_message(env: crate::env::EnvRef, exception: Value, message: Value, has_message: bool, copy: bool) -> RubyResult<Value> {
    if !has_message || (copy && message.to_bits() == exception.to_bits()) {
        return Ok(exception);
    }
    let target = if copy { clone_object(env, exception, Value::NIL)? } else { exception };
    if let Some(target) = Gc::<ExceptionObject>::from_value(target) {
        target.set_message(message);
    }
    Ok(target)
}

fn exception_outcome(call: impl FnOnce(&mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn message_operation(env: crate::env::EnvRef, exception: Value, operation: ExceptionMessage, argument: Value) -> RubyResult<Value> {
    exception_message(env, exception, operation, argument)
}

fn with_message(env: crate::env::EnvRef, exception: Value, args: &crate::rust_method::MethodArgs, copy: bool) -> RubyResult<Value> {
    let has_message = args.len() > 0;
    let message = if has_message { args.get(0) } else { Value::NIL };
    exception_with_message(env, exception, message, has_message, copy)
}

crate::rust_method::rust_method!(nat_rust_exception_initialize_method, |env, exception, args, _, _| with_message(
    env, exception, &args, false
));
crate::rust_method::rust_method!(nat_rust_exception_exception_method, |env, exception, args, _, _| with_message(
    env, exception, &args, true
));
crate::rust_method::rust_method!(nat_rust_exception_eq, |env, exception, args, _, _| {
    message_operation(env, exception, ExceptionMessage::Equal, args.get(0))
});
crate::rust_method::rust_method!(nat_rust_exception_inspect, |env, exception, _, _, _| {
    message_operation(env, exception, ExceptionMessage::Inspect, Value::NIL)
});
crate::rust_method::rust_method!(nat_rust_exception_to_s, |env, exception, _, _, _| {
    message_operation(env, exception, ExceptionMessage::ToS, Value::NIL)
});
crate::rust_method::rust_method!(nat_rust_exception_message_method, |env, exception, _, _, _| {
    message_operation(env, exception, ExceptionMessage::Message, Value::NIL)
});
crate::rust_method::rust_method!(nat_rust_exception_detailed_message, |env, exception, _, keywords, _| {
    let highlight = match keywords.get(0) {
        Some(kwargs) if !kwargs.is_nil() => {
            let name = crate::value::intern_method_name(c"highlight")?;
            let value = crate::send_with_arguments(env, kwargs, c"[]", &[name])?;
            if !value.is_nil() && !value.is_boolean() {
                return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"expected true or false as highlight")]);
            }
            value.is_truthy()
        }
        _ => false,
    };
    let operation = if highlight { ExceptionMessage::HighlightedDetail } else { ExceptionMessage::Detailed };
    message_operation(env, exception, operation, Value::NIL)
});
crate::rust_method::rust_method!(nat_rust_exception_backtrace_method, |_, exception, _, _, _| {
    unsafe { exception_backtrace(exception.to_bits() as *mut c_void, false) }
});
crate::rust_method::rust_method!(nat_rust_exception_backtrace_locations, |_, exception, _, _, _| {
    unsafe { exception_backtrace(exception.to_bits() as *mut c_void, true) }
});
crate::rust_method::rust_method!(nat_rust_exception_cause, |_, exception, _, _, _| Ok(exception_cause(exception)));
crate::rust_method::rust_method!(nat_rust_exception_set_backtrace_method, |env, exception, args, _, _| {
    exception_outcome(|payload| unsafe { nat_rust_exception_set_backtrace(env, exception.to_bits() as *mut c_void, args.get(0), payload) })
});

fn exception_argument(env: crate::env::EnvRef, value: Value) -> crate::RubyResult<*mut c_void> {
    if crate::object::type_of(value) == crate::object::EXCEPTION {
        return Ok(value.to_bits() as *mut c_void);
    }
    let class = crate::send_with_arguments(env, value, c"class", &[])?;
    let name = crate::send_with_arguments(env, class, c"inspect", &[])?;
    let message = crate::send_with_arguments(env, name, c"+", &[crate::format_start(c" can't be coerced into Exception")?])?;
    let error = crate::top_level_constant(env, c"TypeError")?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
    crate::env::raise_exception(env, exception)?;
    Ok(core::ptr::null_mut())
}

#[no_mangle]
extern "C" fn nat_cext_exc_set_message(env: crate::env::EnvRef, exception: Value, message: Value, payload: &mut u64) -> Status {
    crate::write_value_outcome(exception_with_message(env, exception, message, true, false), payload)
}

fn marshal_set_exception_cause(env: crate::env::EnvRef, _: Value, args: crate::rust_call::CallArgs) -> crate::RubyResult<Value> {
    let exception = exception_argument(env, args.get(0))?;
    let cause = exception_argument(env, args.get(1))?;
    let data = exception_data(exception).cast_mut();
    unsafe { (*data).cause = Value::from_bits(cause as u64) };
    Ok(Value::NIL)
}

crate::rust_call::rust_call!(nat_rust_marshal_set_exception_cause, marshal_set_exception_cause);

fn raise_argument_error(env: crate::env::EnvRef, error: RaiseError) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RaiseError::OnlyCause => raise(env, c"ArgumentError", &[Part::Text(b"only cause is given with no arguments")]),
        RaiseError::ExpectedClassOrObject => raise(env, c"TypeError", &[Part::Text(b"exception class/object expected")]),
        RaiseError::ExpectedException => raise(env, c"TypeError", &[Part::Text(b"exception object expected")]),
    };
    outcome
}

fn exception_invalid_backtrace(env: crate::env::EnvRef) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome =
        raise(env, c"TypeError", &[Part::Text(b"backtrace must be an Array of String or an Array of Thread::Backtrace::Location")]);
    outcome
}

fn nat_rust_raise_input(value: Value) -> RaiseInput {
    match crate::object::type_of(value) {
        crate::object::CLASS => RaiseInput::Class,
        crate::object::EXCEPTION => RaiseInput::Exception,
        crate::object::STRING => RaiseInput::String,
        _ => RaiseInput::Other,
    }
}

fn nat_rust_raise_default_class(env: crate::env::EnvRef) -> RubyResult<Value> {
    crate::top_level_constant(env, c"RuntimeError")
}

/// Raises ArgumentError naming any keywords left in `kwargs`.
pub(crate) fn nat_rust_ensure_no_extra_keywords(env: crate::env::EnvRef, kwargs: Value) -> RubyResult<u64> {
    let outcome = (|| {
        let hash = kwargs;
        let keys = crate::send_with_arguments(env, hash, c"keys", &[])?;
        let Some(keys) = Gc::<ArrayObject>::from_value(keys) else { return Ok(0) };
        if keys.len() == 0 {
            return Ok(0);
        }
        let label = crate::format_start(if keys.len() == 1 { c"unknown keyword: " } else { c"unknown keywords: " })?;
        let mut index = 0;
        while let Some(key) = keys.get(index) {
            if index > 0 {
                crate::send_with_arguments(env, label, c"<<", &[crate::format_start(c", ")?])?;
            }
            let inspected = crate::send_with_arguments(env, key, c"inspect", &[])?;
            crate::send_with_arguments(env, label, c"<<", &[inspected])?;
            index = index.wrapping_add(1);
        }
        crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Display(label)])
    })();
    outcome
}

// raise's leftover keywords are unknown.
fn nat_rust_raise_check_keywords(env: crate::env::EnvRef, keywords: *mut c_void, payload: &mut u64) -> Status {
    crate::write_outcome(nat_rust_ensure_no_extra_keywords(env, Value::from_bits(keywords as u64)), payload)
}

// value.exception(message) when it responds to exception, else value.
fn nat_rust_raise_convert(env: crate::env::EnvRef, receiver: Value, message: Value, has_message: bool) -> RubyResult<Value> {
    let outcome = (|| {
        if !crate::responds_to(env, receiver, c"exception")? {
            return Ok(receiver);
        }
        let arguments: &[Value] = if has_message { core::slice::from_ref(&message) } else { &[] };
        crate::send_with_arguments(env, receiver, c"exception", arguments)
    })();
    outcome
}

// klass.new(message), optionally requiring an Exception back.
fn nat_rust_raise_new(
    env: crate::env::EnvRef,
    class: Value,
    message: Value,
    has_message: bool,
    coerce_exception: bool,
) -> RubyResult<Value> {
    let outcome = (|| {
        let arguments: &[Value] = if has_message { core::slice::from_ref(&message) } else { &[] };
        let exception = crate::send_with_arguments(env, class, c"new", arguments)?;
        if coerce_exception && crate::object::type_of(exception) != crate::object::EXCEPTION {
            use crate::errors::Part;
            return crate::errors::raise(env, c"TypeError", &[Part::ClassOf(exception), Part::Text(b" can't be coerced into Exception")]);
        }
        Ok(exception)
    })();
    outcome
}

fn nat_rust_exception_wrap_backtrace_string(value: Value) -> RubyResult<Value> {
    let outcome = Gc::<ArrayObject>::create(1).and_then(|(handle, array)| {
        let _lock = crate::gc::GcLock::new();
        handle.push(value);
        Ok(array)
    });
    outcome
}

// The exception's class name, whether the class is named, and whether it's
// RuntimeError.
fn nat_rust_exception_class_name(exception: Value, info: &mut ExceptionClassName) -> RubyResult<Value> {
    let outcome = (|| {
        let klass = crate::object::real_class(exception);
        let name = crate::module_object::nat_rust_module_name_string(klass)?;
        let runtime_error = !name.is_nil() && {
            let pointer = name.to_bits() as *mut c_void;
            crate::string_object::with_string_bytes(pointer, |bytes| bytes == b"RuntimeError")
        };
        *info = ExceptionClassName { named: !name.is_nil(), runtime_error };
        crate::module_object::nat_rust_module_inspect_string(klass)
    })();
    outcome
}

pub(crate) fn set_cause(exception: Value, cause: Value) {
    if let Some(exception) = Gc::<ExceptionObject>::from_value(exception) {
        exception.set_cause(cause);
    }
}

/// The exception's cause, or nil.
pub(crate) fn exception_cause(exception: Value) -> Value {
    Gc::<ExceptionObject>::from_value(exception).map_or(Value::NIL, |exception| exception.cause())
}

/// Only an invalid jump escapes into Ruby as a LocalJumpError.
pub(crate) fn local_jump_error(env: crate::env::EnvRef, exit_value: Value, is_return: bool) -> RubyResult<Value> {
    let class = crate::top_level_constant(env, c"LocalJumpError")?;
    let message = crate::format_start(if is_return { c"unexpected return" } else { c"break from proc-closure" })?;
    let exception = allocate_exception(class.to_bits() as *mut c_void, message)?;
    let name = crate::value::intern_method_name(c"@exit_value")?;
    crate::instance_variables::access_named_ivar(env, exception, name.to_bits() as *mut c_void, Some(exit_value))?;
    crate::env::raise_exception(env, exception)
}
