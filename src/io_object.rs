// Descriptor primitives behind the IO methods in src/io.rb. The C++
// IoObject embeds the state below so the collector can trace its
// encodings and path.

use crate::{
    args::{nat_rust_argument_value, Args},
    string_object::nat_rust_binary_encoding,
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

const FMODE_SYNC: c_int = 0x4;
const F_GETFD: c_int = 1;
const F_GETFL: c_int = 3;
const FD_CLOEXEC: c_int = 1;
const O_ACCMODE: c_int = 3;
const O_WRONLY: c_int = 1;

// Keep this layout in sync with IoState in io_object.hpp.
#[repr(C)]
pub(crate) struct IoState {
    external_encoding: *mut c_void,
    internal_encoding: *mut c_void,
    path: *mut c_void,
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
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn nat_rust_io_state(io: Value) -> *mut IoState;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
}

fn errno_value() -> Value {
    Value::from_fixnum((unsafe { errno_location().read() } as i64).wrapping_neg())
}

fn integer(value: Value) -> i64 {
    value.as_fixnum().unwrap_or(0)
}

// Operations return nil or a result on success and the negated errno on
// failure, for Ruby to raise. Predicates return booleans.
unsafe fn operate(receiver: Value, args: *const c_void) -> RubyResult<Value> {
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
    receiver: Value, args: *const c_void, _native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(operate(receiver, args), payload) }
}
