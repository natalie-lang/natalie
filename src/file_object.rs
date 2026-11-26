// File path computations.

use crate::{
    array_packer::{nat_rust_pack_argument_error, pack_argument_error},
    byte_buffer::Bytes,
    string_object::allocate_sized_string,
    read_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};

extern "C" {
    fn getcwd(buffer: *mut c_char, size: usize) -> *mut c_char;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_string_encoding(string: *mut c_void) -> *mut c_void;
    fn nat_rust_home_directory(user: *const u8, length: usize, found: *mut bool) -> *const c_char;
}

const PATH_LIMIT: usize = 4096;

fn bytes_of(string: *mut c_void) -> (*const u8, usize) {
    unsafe { (nat_rust_string_bytes(string), nat_rust_string_length(string)) }
}

fn at(bytes: *const u8, index: usize) -> u8 {
    unsafe { bytes.wrapping_add(index).read() }
}

fn extend_raw(output: &mut Bytes, bytes: *const u8, length: usize) {
    let mut index = 0;
    while index < length {
        output.push(at(bytes, index));
        index = index.wrapping_add(1);
    }
}

fn push_current_directory(env: *mut c_void, output: &mut Bytes, native_exception: *mut c_void) -> RubyResult<()> {
    let mut buffer = [0 as c_char; PATH_LIMIT];
    if unsafe { getcwd(buffer.as_mut_ptr(), PATH_LIMIT) }.is_null() {
        pack_argument_error(env, b"error expanding path", native_exception)?;
    }
    extend_raw(output, buffer.as_ptr().cast(), unsafe { strlen(buffer.as_ptr()) });
    Ok(())
}

// Writes `path` with a leading `~` or `~user` replaced by the home directory.
fn push_expanded_tilde(
    env: *mut c_void, output: &mut Bytes, path: *const u8, length: usize, native_exception: *mut c_void,
) -> RubyResult<()> {
    if length == 0 || at(path, 0) != b'~' {
        extend_raw(output, path, length);
        return Ok(());
    }
    let mut user_length: usize = 0;
    while user_length.wrapping_add(1) < length && at(path, user_length.wrapping_add(1)) != b'/' {
        user_length = user_length.wrapping_add(1);
    }
    let mut found = false;
    let home = unsafe { nat_rust_home_directory(path.wrapping_add(1), user_length, &mut found) };
    if !found {
        let mut message = Bytes::new();
        message.extend(b"user ");
        extend_raw(&mut message, path.wrapping_add(1), user_length);
        message.extend(b" doesn't exist");
        let mut detail = 0;
        let status = unsafe {
            nat_rust_pack_argument_error(env, message.data.cast(), message.length, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
    }
    let home_length = unsafe { strlen(home) };
    if home_length == 0 || at(home.cast(), 0) != b'/' {
        pack_argument_error(env, b"non-absolute home", native_exception)?;
    }
    extend_raw(output, home.cast(), home_length);
    let rest = user_length.wrapping_add(1);
    extend_raw(output, path.wrapping_add(rest), length.wrapping_sub(rest));
    Ok(())
}

// Resolves `.` and `..` lexically and collapses repeated separators. A
// leading run of slashes is kept as written, as MRI does.
fn push_normalized(output: &mut Bytes, path: *const u8, length: usize) {
    let mut index = 0;
    while index < length && at(path, index) == b'/' {
        output.push(b'/');
        index = index.wrapping_add(1);
    }
    let root = output.length;
    while index < length {
        let start = index;
        while index < length && at(path, index) != b'/' {
            index = index.wrapping_add(1);
        }
        let size = index.wrapping_sub(start);
        let dot = size == 1 && at(path, start) == b'.';
        let parent = size == 2 && at(path, start) == b'.' && at(path, start.wrapping_add(1)) == b'.';
        if parent {
            let mut end = output.length;
            while end > root && at(output.data, end.wrapping_sub(1)) != b'/' {
                end = end.wrapping_sub(1);
            }
            output.truncate(if end > root { end.wrapping_sub(1) } else { root });
        } else if size != 0 && !dot {
            if output.length > root {
                output.push(b'/');
            }
            extend_raw(output, path.wrapping_add(start), size);
        }
        index = index.wrapping_add(1);
    }
}

fn expand_path(
    env: *mut c_void, path: *mut c_void, directory: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (path_bytes, path_length) = bytes_of(path);
    let mut expanded = Bytes::new();
    push_expanded_tilde(env, &mut expanded, path_bytes, path_length, native_exception)?;

    let relative = expanded.length == 0 || at(expanded.data, 0) != b'/';
    if relative && !directory.is_null() {
        let (directory_bytes, directory_length) = bytes_of(directory);
        let mut joined = Bytes::new();
        extend_raw(&mut joined, directory_bytes, directory_length);
        if joined.last() != Some(b'/') {
            joined.push(b'/');
        }
        extend_raw(&mut joined, expanded.data, expanded.length);
        expanded = Bytes::new();
        push_expanded_tilde(env, &mut expanded, joined.data, joined.length, native_exception)?;
    }

    let mut absolute = Bytes::new();
    if expanded.length == 0 || at(expanded.data, 0) != b'/' {
        push_current_directory(env, &mut absolute, native_exception)?;
        if expanded.length != 0 {
            absolute.push(b'/');
        }
    }
    extend_raw(&mut absolute, expanded.data, expanded.length);

    let mut normalized = Bytes::new();
    push_normalized(&mut normalized, absolute.data, absolute.length);
    if normalized.failed || absolute.failed || expanded.failed {
        return pack_argument_error(env, b"error expanding path", native_exception);
    }

    let encoding = unsafe { nat_rust_string_encoding(path) };
    let (string, bytes) = allocate_sized_string(normalized.length, encoding, native_exception)?;
    let mut index = 0;
    while index < normalized.length {
        unsafe { bytes.wrapping_add(index).write(at(normalized.data, index)) };
        index = index.wrapping_add(1);
    }
    Ok(string)
}

/// # Safety
///
/// The environment and path strings stay live. The directory is null when
/// absent. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_expand_path(
    env: *mut c_void, path: *mut c_void, directory: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(expand_path(env, path, directory, native_exception), payload) }
}

extern "C" {
    fn stat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn lstat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn fstat(fd: core::ffi::c_int, buffer: *mut c_void) -> core::ffi::c_int;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut core::ffi::c_int;
    fn nat_rust_create_file_stat(native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_file_stat_buffer(stat: Value) -> *mut c_void;
}

// Returns a new File::Stat, or the errno as an Integer so Ruby can raise
// with the path it has.
fn stat_path(path: Value, follow: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let (bytes, length) = bytes_of(path.to_bits() as *mut c_void);
    let mut copy = Bytes::new();
    extend_raw(&mut copy, bytes, length);
    copy.push(0);
    let mut detail = 0;
    let status = unsafe { nat_rust_create_file_stat(native_exception, &mut detail) };
    let object = crate::read_value_outcome(status, detail)?;
    let buffer = unsafe { nat_rust_file_stat_buffer(object) };
    let result = unsafe { if follow { stat(copy.data.cast(), buffer) } else { lstat(copy.data.cast(), buffer) } };
    if result != 0 {
        return Ok(Value::from_fixnum(unsafe { errno_location().read() } as i64));
    }
    Ok(object)
}

fn stat_descriptor(fd: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_create_file_stat(native_exception, &mut detail) };
    let object = crate::read_value_outcome(status, detail)?;
    let buffer = unsafe { nat_rust_file_stat_buffer(object) };
    if unsafe { fstat(fd.as_fixnum().unwrap_or(-1) as core::ffi::c_int, buffer) } != 0 {
        return Ok(Value::from_fixnum(unsafe { errno_location().read() } as i64));
    }
    Ok(object)
}

/// # Safety
///
/// The path is a live String, or an Integer descriptor when `descriptor` is
/// set. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_file_stat(
    target: Value, descriptor: bool, follow: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = if descriptor { stat_descriptor(target, native_exception) } else { stat_path(target, follow, native_exception) };
    unsafe { write_value_outcome(result, payload) }
}

#[cfg(target_os = "macos")]
type Mode = u16;
#[cfg(not(target_os = "macos"))]
type Mode = u32;
#[cfg(target_os = "macos")]
const AT_FDCWD: core::ffi::c_int = -2;
#[cfg(not(target_os = "macos"))]
const AT_FDCWD: core::ffi::c_int = -100;
#[cfg(target_os = "macos")]
const AT_EACCESS: core::ffi::c_int = 0x10;
#[cfg(not(target_os = "macos"))]
const AT_EACCESS: core::ffi::c_int = 0x200;

#[repr(C)]
struct TimeValue {
    seconds: i64,
    microseconds: core::ffi::c_long,
}

extern "C" {
    fn faccessat(directory: core::ffi::c_int, path: *const c_char, mode: core::ffi::c_int, flags: core::ffi::c_int) -> core::ffi::c_int;
    fn symlink(from: *const c_char, to: *const c_char) -> core::ffi::c_int;
    fn rename(from: *const c_char, to: *const c_char) -> core::ffi::c_int;
    fn link(from: *const c_char, to: *const c_char) -> core::ffi::c_int;
    fn mkfifo(path: *const c_char, mode: Mode) -> core::ffi::c_int;
    fn chmod(path: *const c_char, mode: Mode) -> core::ffi::c_int;
    fn fchmod(fd: core::ffi::c_int, mode: Mode) -> core::ffi::c_int;
    fn chown(path: *const c_char, uid: u32, gid: u32) -> core::ffi::c_int;
    fn fchown(fd: core::ffi::c_int, uid: u32, gid: u32) -> core::ffi::c_int;
    fn umask(mask: Mode) -> Mode;
    fn readlink(path: *const c_char, buffer: *mut c_char, size: usize) -> isize;
    fn realpath(path: *const c_char, resolved: *mut c_char) -> *mut c_char;
    fn truncate(path: *const c_char, length: i64) -> core::ffi::c_int;
    fn ftruncate(fd: core::ffi::c_int, length: i64) -> core::ffi::c_int;
    fn unlink(path: *const c_char) -> core::ffi::c_int;
    fn flock(fd: core::ffi::c_int, operation: core::ffi::c_int) -> core::ffi::c_int;
    fn utimes(path: *const c_char, times: *const TimeValue) -> core::ffi::c_int;
    fn lutimes(path: *const c_char, times: *const TimeValue) -> core::ffi::c_int;
    fn free(address: *mut c_void);
}

// A NUL-terminated copy of a String argument.
fn c_path(env: *mut c_void, path: Value, native_exception: *mut c_void) -> RubyResult<Bytes> {
    let (bytes, length) = bytes_of(path.to_bits() as *mut c_void);
    let mut copy = Bytes::new();
    let mut index = 0;
    while index < length {
        let byte = at(bytes, index);
        if byte == 0 {
            pack_argument_error(env, b"string contains null byte", native_exception)?;
        }
        copy.push(byte);
        index = index.wrapping_add(1);
    }
    copy.push(0);
    Ok(copy)
}

fn errno_value() -> Value {
    Value::from_fixnum(unsafe { errno_location().read() } as i64)
}

fn outcome(result: core::ffi::c_int) -> Value {
    if result < 0 { errno_value() } else { Value::NIL }
}

fn integer(value: Value) -> i64 {
    value.as_fixnum().unwrap_or(0)
}

const LINK_LIMIT: usize = 4096;

unsafe fn file_operation(env: *mut c_void, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    use crate::args::{nat_rust_argument_value, Args};
    let argument = |index: usize| unsafe {
        if index < Args::count(args) { nat_rust_argument_value(args, index) } else { Value::NIL }
    };
    let path = |index: usize| c_path(env, argument(index), native_exception);
    let fd = |index: usize| integer(argument(index)) as core::ffi::c_int;
    let result = match integer(argument(0)) {
        0 => {
            let file = path(1)?;
            let flags = if argument(3).is_truthy() { AT_EACCESS } else { 0 };
            let mode = integer(argument(2)) as core::ffi::c_int;
            Value::from_bool(unsafe { faccessat(AT_FDCWD, file.data.cast(), mode, flags) } == 0)
        }
        1 => outcome(unsafe { symlink(path(1)?.data.cast(), path(2)?.data.cast()) }),
        2 => outcome(unsafe { rename(path(1)?.data.cast(), path(2)?.data.cast()) }),
        3 => outcome(unsafe { link(path(1)?.data.cast(), path(2)?.data.cast()) }),
        4 => outcome(unsafe { mkfifo(path(1)?.data.cast(), integer(argument(2)) as Mode) }),
        5 => outcome(unsafe { chmod(path(1)?.data.cast(), integer(argument(2)) as Mode) }),
        6 => outcome(unsafe { fchmod(fd(1), integer(argument(2)) as Mode) }),
        7 => outcome(unsafe { chown(path(1)?.data.cast(), integer(argument(2)) as u32, integer(argument(3)) as u32) }),
        8 => outcome(unsafe { fchown(fd(1), integer(argument(2)) as u32, integer(argument(3)) as u32) }),
        9 => Value::from_fixnum(unsafe { umask(integer(argument(1)) as Mode) } as i64),
        10 => {
            let file = path(1)?;
            let mut buffer = [0 as c_char; LINK_LIMIT];
            let size = unsafe { readlink(file.data.cast(), buffer.as_mut_ptr(), LINK_LIMIT) };
            if size < 0 {
                errno_value()
            } else {
                crate::string_object::string_from_bytes(
                    buffer.as_ptr().cast(), size as usize, crate::string_object::utf8_encoding(), native_exception,
                )?
            }
        }
        11 => {
            let file = path(1)?;
            let resolved = unsafe { realpath(file.data.cast(), core::ptr::null_mut()) };
            if resolved.is_null() {
                errno_value()
            } else {
                let length = unsafe { strlen(resolved) };
                let string = crate::string_object::string_from_bytes(
                    resolved.cast(), length, crate::string_object::utf8_encoding(), native_exception,
                );
                unsafe { free(resolved.cast()) };
                string?
            }
        }
        12 => outcome(unsafe { truncate(path(1)?.data.cast(), integer(argument(2))) }),
        13 => outcome(unsafe { ftruncate(fd(1), integer(argument(2))) }),
        14 => outcome(unsafe { unlink(path(1)?.data.cast()) }),
        15 => outcome(unsafe { flock(fd(1), integer(argument(2)) as core::ffi::c_int) }),
        16 => {
            let file = path(1)?;
            let times = [
                TimeValue { seconds: integer(argument(2)), microseconds: integer(argument(3)) as core::ffi::c_long },
                TimeValue { seconds: integer(argument(4)), microseconds: integer(argument(5)) as core::ffi::c_long },
            ];
            let result = unsafe {
                if argument(6).is_truthy() { utimes(file.data.cast(), times.as_ptr()) } else { lutimes(file.data.cast(), times.as_ptr()) }
            };
            outcome(result)
        }
        _ => Value::NIL,
    };
    Ok(result)
}

/// # Safety
///
/// The environment and native argument frame are live, and Ruby has already
/// converted every argument. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_file_operation(
    env: *mut c_void, args: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(file_operation(env, args, native_exception), payload) }
}
