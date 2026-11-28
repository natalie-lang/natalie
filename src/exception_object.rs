use crate::{
    args::nat_rust_argument_value, array_object::ArrayHandle, env::current_exception,
    format_append, format_start, nat_rust_string_create, nat_rust_visit_cell, nat_rust_visit_value,
    object::{clone_object, nat_rust_value_class, nat_rust_value_type, EXCEPTION},
    read_outcome, read_value_outcome, send_operation, send_without_arguments,
    value::{conversion_error, ConversionError},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

const RETURN_JUMP: c_int = 1;
const NO_JUMP: c_int = 2;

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

// An Exception is an object header followed by this data. Rust lays the
// object out itself; exception_object.hpp mirrors the fields for the C++
// handle class that native code throws.
#[repr(C)]
pub(crate) struct ExceptionData {
    message: Value,
    backtrace: *mut c_void,
    backtrace_value: *mut c_void,
    backtrace_locations: *mut c_void,
    cause: *mut c_void,
    break_point: i64,
    jump_type: c_int,
}

const _: () = assert!(core::mem::size_of::<ExceptionData>() == 56);
const _: () = assert!(core::mem::align_of::<ExceptionData>() == 8);
const _: () = assert!(core::mem::offset_of!(ExceptionData, break_point) == 40);
const _: () = assert!(core::mem::offset_of!(ExceptionData, jump_type) == 48);

const EXCEPTION_DATA_OFFSET: usize = 48;
const EXCEPTION_SIZE: usize = EXCEPTION_DATA_OFFSET + core::mem::size_of::<ExceptionData>();

/// The data of an Exception.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_exception_data(exception: *const c_void) -> *const ExceptionData {
    exception.cast::<u8>().wrapping_add(EXCEPTION_DATA_OFFSET).cast()
}

pub(crate) fn allocate_exception(klass: *mut c_void, message: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::EXCEPTION, EXCEPTION_SIZE, native_exception)?;
    unsafe { nat_rust_exception_data(cell.cast()).cast_mut().write(ExceptionData::new(message)) };
    Ok(Value::from_bits(cell as u64))
}

/// A new exception of class `klass` with `message`.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_exception(klass: Value, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(allocate_exception(klass.to_bits() as *mut c_void, message, native_exception), payload) }
}

/// Exception.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_exception(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(allocate_exception(klass.to_bits() as *mut c_void, Value::NIL, native_exception), payload) }
}

/// A copy of an exception, for dup and clone. It keeps the Ruby state and
/// starts with no jump target.
///
/// # Safety
///
/// `source` must be a live Exception and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_exception_object(_: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let source_object = source.to_bits() as *const c_void;
        let copy = allocate_exception(core::ptr::null_mut(), Value::NIL, native_exception)?;
        let copy_object = copy.to_bits() as *const c_void;
        unsafe {
            crate::object::nat_rust_copy_object_data(crate::object::object_header(copy_object), crate::object::object_header(source_object));
            nat_rust_copy_exception_data(nat_rust_exception_data(copy_object).cast_mut(), nat_rust_exception_data(source_object));
        }
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_trace_exception_data(nat_rust_exception_data(object), visitor, native_exception, payload) }
}

extern "C" {
    fn nat_rust_exception_render_backtrace(
        backtrace: *mut c_void,
        locations: bool,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_rescue_pattern_is_local_jump(
        pattern: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_rescue_case_equal(
        env: *mut c_void,
        pattern: Value,
        exception: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

impl ExceptionData {
    fn new(message: Value) -> Self {
        Self {
            message,
            backtrace: null_mut(),
            backtrace_value: null_mut(),
            backtrace_locations: null_mut(),
            cause: null_mut(),
            break_point: 0,
            jump_type: NO_JUMP,
        }
    }

    fn matches_jump(&self, target: i64) -> bool {
        self.jump_type != NO_JUMP && self.break_point != 0 && self.break_point == target
    }
}

/// # Safety
///
/// The environment, arguments, and supplied Ruby objects must stay live
/// across callbacks. The positional count must match the native Args.
/// The keyword hash is null when no keywords remain after removing cause.
/// Both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_for_raise(
    env: *mut c_void,
    args: *const c_void,
    count: usize,
    keywords: *mut c_void,
    cause: Value,
    has_cause: bool,
    current: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut result = 0;
        let argument = |index| {
            (index < count).then(|| unsafe { nat_rust_argument_value(args, index) })
        };
        let error = |error| {
            let mut result = 0;
            let status = unsafe {
                raise_argument_error(env, error, native_exception, &mut result)
            };
            read_value_outcome(status, result)
        };
        let default_class = || {
            let mut result = 0;
            let status = unsafe { nat_rust_raise_default_class(env, native_exception, &mut result) };
            read_value_outcome(status, result)
        };

        let given = argument(0);
        let mut message = argument(1);
        let backtrace = argument(2);
        if !keywords.is_null() {
            if message.is_none() {
                message = Some(Value::from_bits(keywords as u64));
            } else {
                let status = unsafe {
                    nat_rust_raise_check_keywords(env, keywords, native_exception, &mut result)
                };
                read_outcome(status, result)?;
            }
        }
        if given.is_none() && message.is_none() && has_cause {
            return error(RaiseError::OnlyCause);
        }

        let mut receiver = if let Some(value) = given {
            if matches!(unsafe { nat_rust_raise_input(value) }, RaiseInput::Class) {
                if message.is_none() {
                    let status = unsafe {
                        nat_rust_raise_new(
                            env, value, Value::NIL, false, true, native_exception, &mut result,
                        )
                    };
                    return read_value_outcome(status, result);
                }
                value
            } else {
                let status = unsafe {
                    nat_rust_raise_convert(
                        env,
                        value,
                        message.unwrap_or(Value::NIL),
                        message.is_some(),
                        native_exception,
                        &mut result,
                    )
                };
                read_value_outcome(status, result)?
            }
        } else if !current.is_null() {
            Value::from_bits(current as u64)
        } else {
            let class = default_class()?;
            let status = unsafe {
                nat_rust_string_create(c"".as_ptr(), false, native_exception, &mut result)
            };
            message = Some(read_value_outcome(status, result)?);
            class
        };

        let mut kind = unsafe { nat_rust_raise_input(receiver) };
        if message.is_none() {
            match kind {
                RaiseInput::String => {
                    message = Some(receiver);
                    receiver = default_class()?;
                    kind = unsafe { nat_rust_raise_input(receiver) };
                }
                RaiseInput::Exception => return Ok(receiver),
                RaiseInput::Class => {}
                RaiseInput::Other => return error(RaiseError::ExpectedClassOrObject),
            }
        }

        let exception = match kind {
            RaiseInput::Class => {
                let status = unsafe {
                    nat_rust_raise_new(
                        env,
                        receiver,
                        message.unwrap_or(Value::NIL),
                        message.is_some(),
                        false,
                        native_exception,
                        &mut result,
                    )
                };
                let created = read_value_outcome(status, result)?;
                if !matches!(unsafe { nat_rust_raise_input(created) }, RaiseInput::Exception) {
                    return error(RaiseError::ExpectedException);
                }
                created
            }
            RaiseInput::Exception => receiver,
            _ => return error(RaiseError::ExpectedClassOrObject),
        };

        let object = exception.to_bits() as *mut c_void;
        if has_cause && !cause.is_nil() {
            if !matches!(unsafe { nat_rust_raise_input(cause) }, RaiseInput::Exception) {
                return error(RaiseError::ExpectedException);
            }
            let data = nat_rust_exception_data(object).cast_mut();
            unsafe { (*data).cause = cause.to_bits() as *mut c_void };
        }
        if let Some(backtrace) = backtrace {
            let status = unsafe {
                nat_rust_exception_set_backtrace(env, object, backtrace, native_exception, &mut result)
            };
            read_outcome(status, result)?;
        }
        Ok(exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The destination must be writable native exception payload storage.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_exception_data(
    destination: *mut ExceptionData,
    message: Value,
) {
    unsafe { destination.write(ExceptionData::new(message)) };
}

/// # Safety
///
/// The source must be live and the destination writable storage for the copy.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_exception_data(
    destination: *mut ExceptionData,
    source: *const ExceptionData,
) {
    let source = unsafe { &*source };
    // An exception copy retains its Ruby state and starts with no jump target.
    unsafe {
        destination.write(ExceptionData {
            backtrace: source.backtrace,
            backtrace_value: source.backtrace_value,
            backtrace_locations: source.backtrace_locations,
            cause: source.cause,
            ..ExceptionData::new(source.message)
        })
    };
}

/// # Safety
///
/// The payload must belong to a live exception.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_matches_jump(
    data: *const ExceptionData,
    target: i64,
) -> bool {
    unsafe { (*data).matches_jump(target) }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn matches_jump(payload: u64, target: i64) -> bool {
    let data = nat_rust_exception_data(payload as *const c_void);
    unsafe { (*data).matches_jump(target) }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn is_return_jump(payload: u64) -> bool {
    let data = nat_rust_exception_data(payload as *const c_void);
    unsafe { (*data).jump_type == RETURN_JUMP }
}

/// # Safety
///
/// The payload must identify a live native ExceptionObject.
pub(crate) unsafe fn is_local_jump(payload: u64) -> bool {
    let data = nat_rust_exception_data(payload as *const c_void);
    unsafe { (*data).jump_type != NO_JUMP }
}

unsafe fn match_exception(
    env: *mut c_void,
    exception: *mut c_void,
    patterns: &ArrayHandle,
    native_exception: *mut c_void,
) -> RubyResult<bool> {
    let mut payload = 0;
    // An internal return or break may be intercepted only by an explicit
    // LocalJumpError pattern. Check for one before calling any Ruby matcher.
    if unsafe { is_local_jump(exception as u64) } {
        let mut explicitly_matches_jump = false;
        let mut index = 0;
        while let Some(pattern) = patterns.get(index) {
            let status = unsafe {
                nat_rust_rescue_pattern_is_local_jump(pattern, native_exception, &mut payload)
            };
            if read_outcome(status, payload)? != 0 {
                explicitly_matches_jump = true;
                break;
            }
            index = index.wrapping_add(1);
        }
        if !explicitly_matches_jump {
            return Ok(false);
        }
    }

    let count = patterns.len();
    let mut index = 0;
    while index < count {
        let Some(pattern) = patterns.get(index) else { break };
        let status = unsafe {
            nat_rust_rescue_case_equal(env, pattern, exception, native_exception, &mut payload)
        };
        if read_value_outcome(status, payload)?.is_truthy() {
            return Ok(true);
        }
        index = index.wrapping_add(1);
    }
    Ok(false)
}

/// # Safety
///
/// The caller supplies a live exception, environment and Ruby Array. They
/// must remain live across callbacks, and both outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_match_exception(
    env: *mut c_void,
    exception: *mut c_void,
    patterns: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let result = ArrayHandle::from_value(patterns).map_or(Ok(false), |patterns| unsafe {
        match_exception(env, exception, &patterns, native_exception)
    });
    unsafe { write_value_outcome(result.map(Value::from_bool), payload) }
}

/// # Safety
///
/// The native caller keeps the frame and writable exception live across
/// backtrace capture and supplies valid outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_prepare_exception(
    env: *mut c_void,
    exception: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = nat_rust_exception_data(exception).cast_mut();
    // A re-raise keeps the backtrace already captured for this exception.
    if unsafe { (*data).backtrace.is_null() } {
        let status = unsafe { crate::backtrace::nat_rust_env_capture_backtrace(env, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { (*data).backtrace = *payload as *mut c_void };
    }
    if unsafe { (*data).cause.is_null() } {
        let cause = unsafe { current_exception(env) };
        if !cause.is_null() && cause != exception {
            unsafe { (*data).cause = cause };
        }
    }
    Status::Ok
}

/// # Safety
///
/// The receiver must stay live and writable across allocation. The outcome
/// slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_backtrace(
    exception: *mut c_void,
    locations: bool,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = nat_rust_exception_data(exception).cast_mut();
    let cache = if locations {
        unsafe { &raw mut (*data).backtrace_locations }
    } else {
        unsafe { &raw mut (*data).backtrace_value }
    };
    let cached = unsafe { *cache };
    if !cached.is_null() {
        unsafe { *payload = cached as u64 };
        return Status::Ok;
    }
    let backtrace = unsafe { (*data).backtrace };
    if backtrace.is_null() {
        unsafe { *payload = Value::NIL.to_bits() };
        return Status::Ok;
    }

    let status = unsafe {
        nat_rust_exception_render_backtrace(backtrace, locations, native_exception, payload)
    };
    if matches!(status, Status::Ok) {
        unsafe { *cache = *payload as *mut c_void };
    }
    status
}

/// # Safety
///
/// The environment, receiver, and value must stay live across allocation.
/// The receiver must be writable and the outcome slots valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_set_backtrace(
    env: *mut c_void,
    exception: *mut c_void,
    value: Value,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = nat_rust_exception_data(exception).cast_mut();
    if value.is_nil() {
        unsafe {
            (*data).backtrace_value = null_mut();
            *payload = value.to_bits();
        }
        return Status::Ok;
    }

    let replacement = if let Some(array) = ArrayHandle::from_value(value) {
        // An Array of locations, as from backtrace_locations, sets both
        // views. Otherwise every element must be a String.
        let locations = array.len() > 0 && {
            let mut index = 0;
            let mut all = true;
            while let Some(element) = array.get(index) {
                all &= unsafe { crate::object::is_backtrace_location(element) };
                index = index.wrapping_add(1);
            }
            all
        };
        if locations {
            let outcome = (|| {
                let (strings, list) = ArrayHandle::create(array.len(), native_exception)?;
                let mut index = 0;
                while let Some(element) = ArrayHandle::from_value(value).and_then(|array| array.get(index)) {
                    let text = send_without_arguments(env, element, c"to_s", native_exception)?;
                    let mut detail = 0;
                    let status = unsafe { nat_rust_collect_array_element(list, text, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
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
                Err(error) => unsafe { write_value_outcome(Err(error), payload) },
            };
        }
        let mut index = 0;
        while let Some(element) = array.get(index) {
            if !unsafe { crate::object::is_string(element) } {
                return unsafe { exception_invalid_backtrace(env, native_exception, payload) };
            }
            index = index.wrapping_add(1);
        }
        value.to_bits()
    } else if unsafe { crate::object::is_string(value) } {
        let status = unsafe {
            nat_rust_exception_wrap_backtrace_string(value, native_exception, payload)
        };
        if !matches!(status, Status::Ok) {
            return status;
        }
        unsafe { *payload }
    } else {
        return unsafe { exception_invalid_backtrace(env, native_exception, payload) };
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_exception_data(
    data: *const ExceptionData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_value(visitor, data.message, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    let mut children: &[*mut c_void] =
        &[data.backtrace, data.backtrace_value, data.backtrace_locations, data.cause];
    while let Some((&child, rest)) = children.split_first() {
        let status = unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        children = rest;
    }
    Status::Ok
}

#[repr(C)]
struct ExceptionClassName {
    named: bool,
    runtime_error: bool,
}


fn class_name(exception: Value, native_exception: *mut c_void) -> RubyResult<(Value, ExceptionClassName)> {
    let mut info = ExceptionClassName { named: false, runtime_error: false };
    let mut result = 0;
    let status = unsafe { nat_rust_exception_class_name(exception, &mut info, native_exception, &mut result) };
    Ok((read_value_outcome(status, result)?, info))
}

fn expect_string(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::is_string(value) } {
        return Ok(value);
    }
    conversion_error(env, value, c"String", ConversionError::Implicit, native_exception)
}

// Returns the byte length and whether the string contains a newline.
fn scan_string(string: Value) -> (usize, bool) {
    let pointer = string.to_bits() as *mut c_void;
    let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    let mut index = 0;
    while index < length {
        if unsafe { bytes.wrapping_add(index).read() } == b'\n' {
            return (length, true);
        }
        index = index.wrapping_add(1);
    }
    (length, false)
}

fn exception_to_s(env: *mut c_void, exception: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let message = unsafe { (*nat_rust_exception_data(exception.to_bits() as *const c_void)).message };
    if message.is_nil() {
        return class_name(exception, native_exception).map(|(name, _)| name);
    }
    if unsafe { crate::object::is_string(message) } {
        return Ok(message);
    }
    let converted = send_without_arguments(env, message, c"to_s", native_exception)?;
    if unsafe { crate::object::is_string(converted) } {
        return Ok(converted);
    }
    conversion_error(env, message, c"String", ConversionError::BadResult(c"to_s", converted), native_exception)
}

fn exception_inspect(env: *mut c_void, exception: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let (name, _) = class_name(exception, native_exception)?;
    let message = send_without_arguments(env, exception, c"to_s", native_exception)?;
    let message = expect_string(env, message, native_exception)?;
    let (length, multiline) = scan_string(message);
    if length == 0 {
        return Ok(name);
    }
    let shown = if multiline { name } else { message };
    let output = format_start(c"#<", native_exception)?;
    format_append(output, name, c": ", native_exception)?;
    format_append(output, shown, c">", native_exception)?;
    Ok(output)
}

fn raw_backtrace(exception: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut result = 0;
    let status = unsafe {
        nat_rust_exception_backtrace(exception.to_bits() as *mut c_void, false, native_exception, &mut result)
    };
    read_value_outcome(status, result)
}

fn raw_message(exception: Value) -> Value {
    unsafe { (*nat_rust_exception_data(exception.to_bits() as *const c_void)).message }
}

fn exception_eq(env: *mut c_void, exception: Value, other: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if exception.to_bits() == other.to_bits() {
        return Ok(Value::from_bool(true));
    }
    if unsafe { nat_rust_value_type(other) } != EXCEPTION
        || unsafe { nat_rust_value_class(exception) != nat_rust_value_class(other) }
    {
        return Ok(Value::from_bool(false));
    }
    let message = raw_message(other);
    let backtrace = raw_backtrace(other, native_exception)?;
    if !send_operation(env, raw_message(exception), c"==", message, native_exception)?.is_truthy() {
        return Ok(Value::from_bool(false));
    }
    let own = raw_backtrace(exception, native_exception)?;
    Ok(Value::from_bool(send_operation(env, own, c"==", backtrace, native_exception)?.is_truthy()))
}

fn exception_detailed_message(
    env: *mut c_void, exception: Value, highlight: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let message = send_without_arguments(env, exception, c"message", native_exception)?;
    let message = expect_string(env, message, native_exception)?;
    let (name, info) = class_name(exception, native_exception)?;
    if scan_string(message).0 == 0 {
        let text = if info.runtime_error { format_start(c"unhandled exception", native_exception)? } else { name };
        if !highlight {
            return Ok(text);
        }
        let output = format_start(c"\x1b[1;4m", native_exception)?;
        format_append(output, text, c"\x1b[m", native_exception)?;
        return Ok(output);
    }
    if !info.named {
        return Ok(message);
    }
    let (open, close) = if highlight { (c"\x1b[1m", c"\x1b[m\x1b[1m)\x1b[m") } else { (c"", c")") };
    let output = format_start(open, native_exception)?;
    format_append(output, message, if highlight { c" (\x1b[1;4m" } else { c" (" }, native_exception)?;
    format_append(output, name, close, native_exception)?;
    Ok(output)
}

#[repr(u8)]
pub(crate) enum ExceptionMessage {
    ToS,
    Message,
    Inspect,
    Equal,
    Detailed,
    HighlightedDetail,
}

/// # Safety
///
/// The environment, exception and argument stay live across Ruby calls.
/// Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_message(
    env: *mut c_void, exception: Value, operation: ExceptionMessage, argument: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = match operation {
        ExceptionMessage::ToS => exception_to_s(env, exception, native_exception),
        ExceptionMessage::Message => send_without_arguments(env, exception, c"to_s", native_exception),
        ExceptionMessage::Inspect => exception_inspect(env, exception, native_exception),
        ExceptionMessage::Equal => exception_eq(env, exception, argument, native_exception),
        ExceptionMessage::Detailed => exception_detailed_message(env, exception, false, native_exception),
        ExceptionMessage::HighlightedDetail => exception_detailed_message(env, exception, true, native_exception),
    };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment, exception and message stay live across the clone hook.
/// Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_exception_with_message(
    env: *mut c_void, exception: Value, message: Value, has_message: bool, copy: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !has_message || (copy && message.to_bits() == exception.to_bits()) {
            return Ok(exception);
        }
        let target = if copy { unsafe { clone_object(env, exception, Value::NIL, native_exception) }? } else { exception };
        let data = nat_rust_exception_data(target.to_bits() as *const c_void).cast_mut();
        unsafe { (*data).message = message };
        Ok(target)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn exception_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn message_operation(env: *mut c_void, exception: Value, operation: ExceptionMessage, argument: Value, ne: *mut c_void) -> RubyResult<Value> {
    exception_outcome(|payload| unsafe { nat_rust_exception_message(env, exception, operation, argument, ne, payload) })
}

fn with_message(env: *mut c_void, exception: Value, args: &crate::rust_method::MethodArgs, copy: bool, ne: *mut c_void) -> RubyResult<Value> {
    let has_message = args.len() > 0;
    let message = if has_message { args.get(0) } else { Value::NIL };
    exception_outcome(|payload| unsafe { nat_rust_exception_with_message(env, exception, message, has_message, copy, ne, payload) })
}

crate::rust_method::rust_method!(nat_rust_exception_initialize_method, |env, exception, args, _, _, ne| with_message(env, exception, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_exception_exception_method, |env, exception, args, _, _, ne| with_message(env, exception, &args, true, ne));
crate::rust_method::rust_method!(nat_rust_exception_eq, |env, exception, args, _, _, ne| {
    message_operation(env, exception, ExceptionMessage::Equal, args.get(0), ne)
});
crate::rust_method::rust_method!(nat_rust_exception_inspect, |env, exception, _, _, _, ne| {
    message_operation(env, exception, ExceptionMessage::Inspect, Value::NIL, ne)
});
crate::rust_method::rust_method!(nat_rust_exception_to_s, |env, exception, _, _, _, ne| {
    message_operation(env, exception, ExceptionMessage::ToS, Value::NIL, ne)
});
crate::rust_method::rust_method!(nat_rust_exception_message_method, |env, exception, _, _, _, ne| {
    message_operation(env, exception, ExceptionMessage::Message, Value::NIL, ne)
});
crate::rust_method::rust_method!(nat_rust_exception_detailed_message, |env, exception, _, keywords, _, ne| {
    let highlight = match keywords.get(0) {
        Some(kwargs) if !kwargs.is_nil() => {
            let name = crate::value::intern_method_name(c"highlight", ne)?;
            crate::send_with_arguments(env, kwargs, c"[]", &[name], ne)?.is_truthy()
        }
        _ => false,
    };
    let operation = if highlight { ExceptionMessage::HighlightedDetail } else { ExceptionMessage::Detailed };
    message_operation(env, exception, operation, Value::NIL, ne)
});
crate::rust_method::rust_method!(nat_rust_exception_backtrace_method, |_, exception, _, _, _, ne| {
    exception_outcome(|payload| unsafe { nat_rust_exception_backtrace(exception.to_bits() as *mut c_void, false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_exception_backtrace_locations, |_, exception, _, _, _, ne| {
    exception_outcome(|payload| unsafe { nat_rust_exception_backtrace(exception.to_bits() as *mut c_void, true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_exception_cause, |_, exception, _, _, _, _| {
    let cause = unsafe { (*nat_rust_exception_data(exception.to_bits() as *mut c_void)).cause };
    Ok(if cause.is_null() { Value::NIL } else { Value::from_bits(cause as u64) })
});
crate::rust_method::rust_method!(nat_rust_exception_set_backtrace_method, |env, exception, args, _, _, ne| {
    exception_outcome(|payload| unsafe { nat_rust_exception_set_backtrace(env, exception.to_bits() as *mut c_void, args.get(0), ne, payload) })
});

fn exception_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> crate::RubyResult<*mut c_void> {
    if unsafe { crate::object::nat_rust_value_type(value) } == crate::object::EXCEPTION {
        return Ok(value.to_bits() as *mut c_void);
    }
    let class = crate::send_with_arguments(env, value, c"class", &[], ne)?;
    let name = crate::send_with_arguments(env, class, c"inspect", &[], ne)?;
    let message = crate::send_with_arguments(env, name, c"+", &[crate::format_start(c" can't be coerced into Exception", ne)?], ne)?;
    let error = crate::top_level_constant(env, c"TypeError", ne)?;
    let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }?;
    Ok(core::ptr::null_mut())
}

fn marshal_set_exception_cause(env: *mut c_void, _: Value, args: crate::rust_call::CallArgs, ne: *mut c_void) -> crate::RubyResult<Value> {
    let exception = exception_argument(env, args.get(0), ne)?;
    let cause = exception_argument(env, args.get(1), ne)?;
    let data = nat_rust_exception_data(exception).cast_mut();
    unsafe { (*data).cause = cause };
    Ok(Value::NIL)
}

crate::rust_call::rust_call!(nat_rust_marshal_set_exception_cause, marshal_set_exception_cause);

unsafe fn raise_argument_error(env: *mut c_void, error: RaiseError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        RaiseError::OnlyCause => raise(env, c"ArgumentError", &[Part::Text(b"only cause is given with no arguments")], native_exception),
        RaiseError::ExpectedClassOrObject => raise(env, c"TypeError", &[Part::Text(b"exception class/object expected")], native_exception),
        RaiseError::ExpectedException => raise(env, c"TypeError", &[Part::Text(b"exception object expected")], native_exception),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn exception_invalid_backtrace(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"TypeError", &[Part::Text(b"backtrace must be an Array of String or an Array of Thread::Backtrace::Location")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_raise_input(value: Value) -> RaiseInput {
    match unsafe { crate::object::nat_rust_value_type(value) } {
        crate::object::CLASS => RaiseInput::Class,
        crate::object::EXCEPTION => RaiseInput::Exception,
        crate::object::STRING => RaiseInput::String,
        _ => RaiseInput::Other,
    }
}

unsafe fn nat_rust_raise_default_class(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::top_level_constant(env, c"RuntimeError", native_exception), payload) }
}

/// Raises ArgumentError naming any keywords left in `kwargs`.
///
/// # Safety
///
/// `kwargs` must be a live Hash and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_ensure_no_extra_keywords(env: *mut c_void, kwargs: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let hash = kwargs;
        let keys = crate::send_with_arguments(env, hash, c"keys", &[], native_exception)?;
        let Some(keys) = crate::array_object::ArrayHandle::from_value(keys) else { return Ok(0) };
        if keys.len() == 0 {
            return Ok(0);
        }
        let label = crate::format_start(if keys.len() == 1 { c"unknown keyword: " } else { c"unknown keywords: " }, native_exception)?;
        let mut index = 0;
        while let Some(key) = keys.get(index) {
            if index > 0 {
                crate::send_with_arguments(env, label, c"<<", &[crate::format_start(c", ", native_exception)?], native_exception)?;
            }
            let inspected = crate::send_with_arguments(env, key, c"inspect", &[], native_exception)?;
            crate::send_with_arguments(env, label, c"<<", &[inspected], native_exception)?;
            index = index.wrapping_add(1);
        }
        crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Display(label)], native_exception)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

// raise's leftover keywords are unknown.
unsafe fn nat_rust_raise_check_keywords(env: *mut c_void, keywords: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_ensure_no_extra_keywords(env, Value::from_bits(keywords as u64), native_exception, payload) }
}

// value.exception(message) when it responds to exception, else value.
unsafe fn nat_rust_raise_convert(env: *mut c_void, receiver: Value, message: Value, has_message: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        if !crate::responds_to(env, receiver, c"exception", native_exception)? {
            return Ok(receiver);
        }
        let arguments: &[Value] = if has_message { core::slice::from_ref(&message) } else { &[] };
        crate::send_with_arguments(env, receiver, c"exception", arguments, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// klass.new(message), optionally requiring an Exception back.
unsafe fn nat_rust_raise_new(
    env: *mut c_void, class: Value, message: Value, has_message: bool, coerce_exception: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let arguments: &[Value] = if has_message { core::slice::from_ref(&message) } else { &[] };
        let exception = crate::send_with_arguments(env, class, c"new", arguments, native_exception)?;
        if coerce_exception && unsafe { crate::object::nat_rust_value_type(exception) } != crate::object::EXCEPTION {
            use crate::errors::Part;
            return crate::errors::raise(env, c"TypeError", &[Part::ClassOf(exception), Part::Text(b" can't be coerced into Exception")], native_exception);
        }
        Ok(exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_exception_wrap_backtrace_string(value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::array_object::ArrayHandle::create(1, native_exception).and_then(|(handle, array)| {
        let _lock = crate::gc::GcLock::new();
        unsafe { handle.push_locked(value) };
        Ok(array)
    });
    unsafe { write_value_outcome(outcome, payload) }
}

// The exception's class name, whether the class is named, and whether it's
// RuntimeError.
unsafe fn nat_rust_exception_class_name(exception: Value, info: *mut ExceptionClassName, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn nat_rust_module_inspect_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
        fn nat_rust_module_name_string(module: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    }
    let outcome = (|| {
        let klass = crate::object::real_class(exception);
        let mut detail = 0;
        let status = unsafe { nat_rust_module_name_string(klass, native_exception, &mut detail) };
        let name = read_value_outcome(status, detail)?;
        let runtime_error = !name.is_nil() && {
            let pointer = name.to_bits() as *mut c_void;
            let length = unsafe { crate::string_object::string_length_at(pointer) };
            length == 12 && unsafe { core::ptr::slice_from_raw_parts(crate::string_object::string_bytes_address(pointer), 12).as_ref() } == Some(b"RuntimeError".as_slice())
        };
        unsafe { info.write(ExceptionClassName { named: !name.is_nil(), runtime_error }) };
        let status = unsafe { nat_rust_module_inspect_string(klass, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn set_cause(exception: Value, cause: Value) {
    let data = nat_rust_exception_data(exception.to_bits() as *const c_void).cast_mut();
    unsafe { (*data).cause = cause.to_bits() as *mut c_void };
}

/// The exception's cause, or nil.
pub(crate) fn exception_cause(exception: Value) -> Value {
    let cause = unsafe { (*nat_rust_exception_data(exception.to_bits() as *const c_void)).cause };
    if cause.is_null() { Value::NIL } else { Value::from_bits(cause as u64) }
}

/// A LocalJumpError carrying `exit_value` to the frame at `break_point`: a
/// `return` when `is_return`, else a `break`.
pub(crate) fn local_jump_error(env: *mut c_void, exit_value: Value, is_return: bool, break_point: i64, ne: *mut c_void) -> RubyResult<u64> {
    const BREAK_JUMP: c_int = 0;
    let class = crate::top_level_constant(env, c"LocalJumpError", ne)?;
    let message = crate::format_start(if is_return { c"unexpected return" } else { c"break from proc-closure" }, ne)?;
    let exception = allocate_exception(class.to_bits() as *mut c_void, message, ne)?;
    let data = nat_rust_exception_data(exception.to_bits() as *const c_void).cast_mut();
    unsafe {
        (*data).jump_type = if is_return { RETURN_JUMP } else { BREAK_JUMP };
        if break_point != 0 {
            (*data).break_point = break_point;
        }
    }
    let name = crate::value::intern_method_name(c"@exit_value", ne)?;
    unsafe { crate::instance_variables::access_named_ivar(env, exception, name.to_bits() as *mut c_void, Some(exit_value), ne) }?;
    match unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) } {
        Err(crate::RubyExit::Exception(prepared)) => Ok(prepared),
        Err(exit) => Err(exit),
        Ok(_) => Ok(exception.to_bits()),
    }
}
