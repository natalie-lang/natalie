// Descriptor primitives behind the IO methods in src/io.rb. The C++
// IoObject embeds the state below so the collector can trace its
// encodings and path.

use crate::{
    args::{nat_rust_argument_value, Args},
    integer_methods::integer_error,
    send_with_arguments,
    string_object::nat_rust_binary_encoding,
    value::{coerce_value, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

const FMODE_READABLE: c_int = 0x1;
const FMODE_SYNC: c_int = 0x4;
const F_GETFD: c_int = 1;
const F_GETFL: c_int = 3;
const FD_CLOEXEC: c_int = 1;
const O_ACCMODE: c_int = 3;
const O_WRONLY: c_int = 1;
const O_RDONLY: c_int = 0;
#[cfg(target_os = "macos")]
const FIONREAD: core::ffi::c_ulong = 0x4004_667f;
#[cfg(not(target_os = "macos"))]
const FIONREAD: core::ffi::c_ulong = 0x541b;
const F_SETFL: c_int = 4;
const EINTR: c_int = 4;
#[cfg(target_os = "macos")]
const EAGAIN: c_int = 35;
#[cfg(not(target_os = "macos"))]
const EAGAIN: c_int = 11;
#[cfg(target_os = "macos")]
const O_NONBLOCK: c_int = 0x4;
#[cfg(not(target_os = "macos"))]
const O_NONBLOCK: c_int = 0x800;

// Keep this layout in sync with IoState in io_object.hpp.
#[repr(C)]
pub(crate) struct IoState {
    external_encoding: *mut c_void,
    internal_encoding: *mut c_void,
    path: *mut c_void,
    read_buffer: *mut c_void,
    fileptr: *mut c_void,
    fmode: c_int,
    fileno: c_int,
    pid: c_int,
    lineno: c_int,
    // A std::atomic<bool> in C++, which has the same layout.
    closed: bool,
    autoclose: bool,
}

extern "C" {
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    fn fsync(fd: c_int) -> c_int;
    #[cfg(not(target_os = "macos"))]
    fn fdatasync(fd: c_int) -> c_int;
    #[cfg(not(target_os = "macos"))]
    fn posix_fadvise(fd: c_int, offset: i64, length: i64, advice: c_int) -> c_int;
    fn isatty(fd: c_int) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn pread(fd: c_int, buffer: *mut c_void, count: usize, offset: i64) -> isize;
    fn ioctl(fd: c_int, request: core::ffi::c_ulong, ...) -> c_int;
    fn pwrite(fd: c_int, buffer: *const c_void, count: usize, offset: i64) -> isize;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn nat_rust_io_state(io: Value) -> *mut IoState;
    fn nat_rust_io_read_buffer(io: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_io_blocking_read(
        env: *mut c_void, io: Value, buffer: *mut u8, count: usize, result: *mut isize, native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn read(fd: c_int, buffer: *mut c_void, count: usize) -> isize;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
}

fn errno_value() -> Value {
    Value::from_fixnum((unsafe { errno_location().read() } as i64).wrapping_neg())
}

fn integer(value: Value) -> i64 {
    value.as_fixnum().unwrap_or(0)
}

fn errno() -> c_int {
    unsafe { errno_location().read() }
}

fn string_span(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) }
}

fn check_open(env: *mut c_void, state: &IoState, native_exception: *mut c_void) -> RubyResult<()> {
    if state.closed {
        return integer_error(env, c"IOError", c"closed stream", native_exception);
    }
    Ok(())
}

// Writes every byte, retrying after EINTR and EAGAIN. Returns the byte count
// or the negated errno.
fn write_all(fd: c_int, bytes: *const u8, length: usize) -> i64 {
    let mut written: usize = 0;
    while written < length {
        let result = unsafe { write(fd, bytes.wrapping_add(written).cast(), length.wrapping_sub(written)) };
        if result < 0 {
            let code = errno();
            if code == EINTR || code == EAGAIN {
                continue;
            }
            return (code as i64).wrapping_neg();
        }
        written = written.wrapping_add(result as usize);
    }
    written as i64
}

fn single_write(fd: c_int, string: Value, skip_empty: bool) -> Value {
    let (bytes, length) = string_span(string);
    if length == 0 && skip_empty {
        return Value::from_fixnum(0);
    }
    let result = unsafe { write(fd, bytes.cast(), length) };
    if result < 0 { errno_value() } else { Value::from_fixnum(result as i64) }
}

// The byte offset of `needle` in `haystack`, ignoring encodings.
fn byte_index(haystack: Value, needle: Value, start: usize) -> Option<usize> {
    let (bytes, length) = string_span(haystack);
    let (pattern, pattern_length) = string_span(needle);
    if pattern_length > length {
        return None;
    }
    let mut offset = start;
    let last = length.wrapping_sub(pattern_length);
    while offset <= last {
        let mut matched: usize = 0;
        while matched < pattern_length
            && unsafe { bytes.wrapping_add(offset.wrapping_add(matched)).read() }
                == unsafe { pattern.wrapping_add(matched).read() }
        {
            matched = matched.wrapping_add(1);
        }
        if matched == pattern_length {
            return Some(offset);
        }
        offset = offset.wrapping_add(1);
    }
    None
}

unsafe fn write_objects(env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    let mut total: i64 = 0;
    let mut index = 0;
    while index < count {
        let state = unsafe { &mut *nat_rust_io_state(receiver) };
        check_open(env, state, native_exception)?;
        let object = unsafe { nat_rust_argument_value(args, index) };
        let string = coerce_value(env, object, ValueConversion::Stringify, native_exception)?;
        let (bytes, length) = string_span(string);
        if length != 0 {
            let state = unsafe { &mut *nat_rust_io_state(receiver) };
            let result = write_all(state.fileno, bytes, length);
            if result < 0 {
                send_with_arguments(env, receiver, c"__write_failed", &[Value::from_fixnum(result.wrapping_neg())], native_exception)?;
            }
            if state.fmode & FMODE_SYNC != 0 {
                unsafe { fsync(state.fileno) };
            }
            total = total.wrapping_add(result);
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::from_fixnum(total))
}

/// # Safety
///
/// The environment, receiver IO, and native argument frame are live. Both
/// outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_write(
    env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(write_objects(env, receiver, args, native_exception), payload) }
}

// Operations return nil or a result on success and the negated errno on
// failure, for Ruby to raise. Predicates return booleans.
unsafe fn operate(env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let argument = |index: usize| unsafe {
        if index < Args::count(args) { nat_rust_argument_value(args, index) } else { Value::NIL }
    };
    let state = unsafe { &mut *nat_rust_io_state(receiver) };
    let fd = state.fileno;
    let result = match integer(argument(0)) {
        0 => Value::from_bool(state.closed),
        1 => Value::from_fixnum(fd as i64),
        2 => {
            if state.path.is_null() { Value::NIL } else { Value::from_bits(state.path as u64) }
        }
        3 => {
            let command = integer(argument(1)) as c_int;
            let value = argument(2);
            let result = unsafe {
                if value.is_nil() {
                    fcntl(fd, command)
                } else if integer(argument(3)) == 1 {
                    let bytes = nat_rust_string_bytes(value.to_bits() as *mut c_void);
                    fcntl(fd, command, bytes as *const c_char)
                } else {
                    fcntl(fd, command, integer(value) as c_int)
                }
            };
            if result < 0 { errno_value() } else { Value::from_fixnum(result as i64) }
        }
        4 => {
            if unsafe { fsync(fd) } < 0 { errno_value() } else { Value::NIL }
        }
        5 => {
            #[cfg(not(target_os = "macos"))]
            if unsafe { fdatasync(fd) } < 0 {
                return Ok(errno_value());
            }
            Value::NIL
        }
        6 => {
            let flags = unsafe { fcntl(fd, F_GETFD) };
            if flags < 0 { errno_value() } else { Value::from_bool(flags & FD_CLOEXEC != 0) }
        }
        9 => Value::from_bool(unsafe { isatty(fd) } == 1),
        10 => {
            #[cfg(not(target_os = "macos"))]
            {
                let (advice, offset, length) = (integer(argument(1)) as c_int, integer(argument(2)), integer(argument(3)));
                let result = unsafe { posix_fadvise(fd, offset, length, advice) };
                if result != 0 {
                    return Ok(Value::from_fixnum((result as i64).wrapping_neg()));
                }
            }
            Value::NIL
        }
        11 => {
            if state.pid == -1 { Value::NIL } else { Value::from_fixnum(state.pid as i64) }
        }
        12 => Value::from_bool(unsafe { fcntl(fd, F_GETFL) } & O_ACCMODE != O_WRONLY),
        13 => Value::from_fixnum(state.lineno as i64),
        14 => {
            state.lineno = integer(argument(1)) as c_int;
            Value::NIL
        }
        15 => Value::from_bool(state.autoclose),
        16 => {
            state.autoclose = argument(1).is_truthy();
            Value::NIL
        }
        17 => Value::from_bool(state.external_encoding == unsafe { nat_rust_binary_encoding() }),
        18 => Value::from_bool(state.fmode & FMODE_SYNC != 0),
        19 => {
            if argument(1).is_truthy() {
                state.fmode |= FMODE_SYNC;
            } else {
                state.fmode &= !FMODE_SYNC;
            }
            Value::NIL
        }
        20 => {
            let string = coerce_value(env, argument(1), ValueConversion::Stringify, native_exception)?;
            let state = unsafe { &mut *nat_rust_io_state(receiver) };
            single_write(state.fileno, string, true)
        }
        21 => {
            let string = coerce_value(env, argument(1), ValueConversion::Stringify, native_exception)?;
            let state = unsafe { &mut *nat_rust_io_state(receiver) };
            let flags = unsafe { fcntl(state.fileno, F_GETFL) };
            if flags < 0 {
                return Ok(errno_value());
            }
            if flags & O_NONBLOCK == 0 && unsafe { fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK) } < 0 {
                return Ok(errno_value());
            }
            single_write(state.fileno, string, false)
        }
        22 => {
            let string = coerce_value(env, argument(1), ValueConversion::Stringify, native_exception)?;
            let state = unsafe { &mut *nat_rust_io_state(receiver) };
            let (bytes, length) = string_span(string);
            let result = unsafe { pwrite(state.fileno, bytes.cast(), length, integer(argument(2))) };
            if result < 0 { errno_value() } else { Value::from_fixnum(result as i64) }
        }
        23 => Value::from_bool(unsafe { fcntl(fd, F_GETFL) } & O_ACCMODE != O_RDONLY),
        24 => {
            let mut detail = 0;
            let status = unsafe { nat_rust_io_read_buffer(receiver, native_exception, &mut detail) };
            crate::read_value_outcome(status, detail)?
        }
        26 => {
            let mut available: c_int = 0;
            if unsafe { ioctl(fd, FIONREAD, &mut available as *mut c_int) } < 0 {
                errno_value()
            } else {
                Value::from_fixnum(available as i64)
            }
        }
        27 => {
            let count = integer(argument(1)) as usize;
            let (string, bytes) =
                crate::string_object::allocate_sized_string(count, unsafe { nat_rust_binary_encoding() }, native_exception)?;
            let state = unsafe { &mut *nat_rust_io_state(receiver) };
            let result = unsafe { pread(state.fileno, bytes.cast(), count, integer(argument(2))) };
            if result < 0 {
                errno_value()
            } else {
                crate::array_object::array_pair(string, Value::from_fixnum(result as i64), native_exception)?
            }
        }
        28 => {
            let count = integer(argument(1)) as usize;
            let (string, bytes) =
                crate::string_object::allocate_sized_string(count, unsafe { nat_rust_binary_encoding() }, native_exception)?;
            let result = if argument(2).is_truthy() {
                let state = unsafe { &mut *nat_rust_io_state(receiver) };
                let flags = unsafe { fcntl(state.fileno, F_GETFL) };
                if flags >= 0 && flags & O_NONBLOCK == 0 {
                    unsafe { fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK) };
                }
                unsafe { read(state.fileno, bytes.cast(), count) }
            } else {
                let mut result: isize = 0;
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_io_blocking_read(env, receiver, bytes, count, &mut result, native_exception, &mut detail)
                };
                crate::read_outcome(status, detail)?;
                result
            };
            if result < 0 {
                errno_value()
            } else {
                crate::array_object::array_pair(string, Value::from_fixnum(result as i64), native_exception)?
            }
        }
        29 => Value::from_bool(state.fmode & FMODE_READABLE != 0),
        25 => match byte_index(argument(1), argument(2), integer(argument(3)) as usize) {
            Some(offset) => Value::from_fixnum(offset as i64),
            None => Value::NIL,
        },
        _ => Value::NIL,
    };
    Ok(result)
}

/// # Safety
///
/// The receiver is a live IO and the native argument frame is live. Both
/// outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_operation(
    env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(operate(env, receiver, args, native_exception), payload) }
}
