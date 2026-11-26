// File path computations.

use crate::{
    rust_call::{rust_call, CallArgs},
    value::{coerce_value, ValueConversion},
    array_packer::{pack_argument_error_status, pack_argument_error},
    byte_buffer::Bytes,
    string_object::allocate_sized_string,
    read_outcome, write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};

extern "C" {
    fn getcwd(buffer: *mut c_char, size: usize) -> *mut c_char;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_home_directory(user: *const u8, length: usize, found: *mut bool) -> *const c_char;
}

const PATH_LIMIT: usize = 4096;

fn bytes_of(string: *mut c_void) -> (*const u8, usize) {
    unsafe { (crate::string_object::string_bytes_address(string), crate::string_object::string_length_at(string)) }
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
            pack_argument_error_status(env, message.data.cast(), message.length, native_exception, &mut detail)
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

    let encoding = unsafe { crate::string_object::string_encoding(path) };
    let (string, bytes) = allocate_sized_string(normalized.length, encoding, native_exception)?;
    let mut index = 0;
    while index < normalized.length {
        unsafe { bytes.wrapping_add(index).write(at(normalized.data, index)) };
        index = index.wrapping_add(1);
    }
    Ok(string)
}

extern "C" {
    fn stat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn lstat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn fstat(fd: core::ffi::c_int, buffer: *mut c_void) -> core::ffi::c_int;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut core::ffi::c_int;
    fn nat_file_stat_size() -> usize;
    fn nat_file_stat_field(status: *const c_void, index: core::ffi::c_int, value: *mut i64) -> bool;
}

// Returns a new File::Stat, or the errno as an Integer.
fn stat_path(path: Value, follow: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    let (bytes, length) = bytes_of(path.to_bits() as *mut c_void);
    let mut copy = Bytes::new();
    extend_raw(&mut copy, bytes, length);
    copy.push(0);
    let object = new_file_stat(native_exception)?;
    let buffer = file_stat_buffer(object);
    let result = unsafe { if follow { stat(copy.data.cast(), buffer) } else { lstat(copy.data.cast(), buffer) } };
    if result != 0 {
        return Ok(Value::from_fixnum(unsafe { errno_location().read() } as i64));
    }
    Ok(object)
}

fn stat_descriptor(fd: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let object = new_file_stat(native_exception)?;
    let buffer = file_stat_buffer(object);
    if unsafe { fstat(fd.as_fixnum().unwrap_or(-1) as core::ffi::c_int, buffer) } != 0 {
        return Ok(Value::from_fixnum(unsafe { errno_location().read() } as i64));
    }
    Ok(object)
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

fn integer(value: Value) -> i64 {
    value.as_fixnum().unwrap_or(0)
}

const LINK_LIMIT: usize = 4096;

fn raise_errno(env: *mut c_void, path: Option<Value>, code: i64, native_exception: *mut c_void) -> RubyResult<Value> {
    let class = crate::top_level_constant(env, c"SystemCallError", native_exception)?;
    let code = Value::from_fixnum(code);
    let exception = match path {
        Some(path) => crate::send_with_arguments(env, class, c"exception", &[path, code], native_exception)?,
        None => crate::send_with_arguments(env, class, c"exception", &[code], native_exception)?,
    };
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), native_exception) }
}

// nil on success, or raises the errno with the path.
fn checked(env: *mut c_void, result: core::ffi::c_int, path: Option<Value>, native_exception: *mut c_void) -> RubyResult<Value> {
    if result < 0 {
        let code = unsafe { errno_location().read() } as i64;
        return raise_errno(env, path, code, native_exception);
    }
    Ok(Value::from_fixnum(0))
}

fn path_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    crate::dir_object::path_argument(env, value, native_exception)
}

fn native_integer(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, native_exception)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", native_exception),
    }
}

// An Integer argument that must fit a C int, as MRI's NUM2INT checks.
fn int_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    let number = native_integer(env, value, native_exception)?;
    if number < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too small to convert to 'int'", native_exception);
    }
    if number > i32::MAX as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'int'", native_exception);
    }
    Ok(number)
}

// A uid or gid, where nil means "leave unchanged".
fn owner_id(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<u32> {
    if value.is_nil() {
        return Ok(u32::MAX);
    }
    let number = native_integer(env, value, native_exception)?;
    if number < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too small to convert to 'unsigned int'", native_exception);
    }
    if number > u32::MAX as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'unsigned int'", native_exception);
    }
    Ok(number as u32)
}

// A File::Stat for a path or, when `allow_io` is set, an IO-like object.
// On failure, returns nil when `quiet` is set and raises otherwise.
fn stat_object(
    env: *mut c_void, target: Value, follow: bool, quiet: bool, allow_io: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if allow_io && crate::responds_to(env, target, c"to_io", native_exception)? {
        let io = crate::send_with_arguments(env, target, c"to_io", &[], native_exception)?;
        let fd = crate::send_with_arguments(env, io, c"fileno", &[], native_exception)?;
        let result = stat_descriptor(fd, native_exception)?;
        return match result.as_fixnum() {
            Some(_) if quiet => Ok(Value::NIL),
            Some(code) => raise_errno(env, None, code, native_exception),
            None => Ok(result),
        };
    }
    let path = path_argument(env, target, native_exception)?;
    let result = stat_path(path, follow, native_exception)?;
    match result.as_fixnum() {
        Some(_) if quiet => Ok(Value::NIL),
        Some(code) => raise_errno(env, Some(path), code, native_exception),
        None => Ok(result),
    }
}

fn file_descriptor(env: *mut c_void, file: Value, native_exception: *mut c_void) -> RubyResult<core::ffi::c_int> {
    let fd = crate::send_with_arguments(env, file, c"fileno", &[], native_exception)?;
    Ok(fd.as_fixnum().unwrap_or(-1) as core::ffi::c_int)
}

fn utf8_string(bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    crate::string_object::string_from_bytes(bytes, length, crate::string_object::utf8_encoding(), native_exception)
}

fn file_umask(env: *mut c_void, mask: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if mask.is_nil() {
        let current = unsafe { umask(0) };
        unsafe { umask(current) };
        return Ok(Value::from_fixnum(current as i64));
    }
    let mask = int_argument(env, mask, native_exception)?;
    Ok(Value::from_fixnum(unsafe { umask(mask as Mode) } as i64))
}

fn file_readlink(env: *mut c_void, path: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let path = path_argument(env, path, native_exception)?;
    let file = c_path(env, path, native_exception)?;
    let mut buffer = [0 as c_char; LINK_LIMIT];
    let size = unsafe { readlink(file.data.cast(), buffer.as_mut_ptr(), LINK_LIMIT) };
    if size < 0 {
        return checked(env, -1, Some(path), native_exception);
    }
    utf8_string(buffer.as_ptr().cast(), size as usize, native_exception)
}

fn file_realpath(env: *mut c_void, path: Value, directory: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut path = path_argument(env, path, native_exception)?;
    if !directory.is_nil() {
        let directory = path_argument(env, directory, native_exception)?;
        let joined = crate::send_with_arguments(env, directory, c"+", &[crate::format_start(c"/", native_exception)?], native_exception)?;
        path = crate::send_with_arguments(env, joined, c"+", &[path], native_exception)?;
    }
    let file = c_path(env, path, native_exception)?;
    let resolved = unsafe { realpath(file.data.cast(), core::ptr::null_mut()) };
    if resolved.is_null() {
        return checked(env, -1, Some(path), native_exception);
    }
    let string = utf8_string(resolved.cast(), unsafe { strlen(resolved) }, native_exception);
    unsafe { free(resolved.cast()) };
    string
}

fn file_utime(env: *mut c_void, args: CallArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let path = path_argument(env, args.get(0), native_exception)?;
    let file = c_path(env, path, native_exception)?;
    let times = [
        TimeValue { seconds: integer(args.get(1)), microseconds: integer(args.get(2)) as core::ffi::c_long },
        TimeValue { seconds: integer(args.get(3)), microseconds: integer(args.get(4)) as core::ffi::c_long },
    ];
    let result = unsafe {
        if args.get(5).is_truthy() { utimes(file.data.cast(), times.as_ptr()) } else { lutimes(file.data.cast(), times.as_ptr()) }
    };
    checked(env, result, Some(path), native_exception)
}

fn file_flock(env: *mut c_void, file: Value, operation: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let operation = native_integer(env, operation, native_exception)? as core::ffi::c_int;
    let fd = file_descriptor(env, file, native_exception)?;
    loop {
        if unsafe { flock(fd, operation) } == 0 {
            return Ok(Value::from_fixnum(0));
        }
        let code = unsafe { errno_location().read() };
        if code == EWOULDBLOCK {
            return Ok(Value::from_bool(false));
        }
        if code != EINTR {
            return raise_errno(env, None, code as i64, native_exception);
        }
    }
}

const EINTR: core::ffi::c_int = 4;
#[cfg(target_os = "macos")]
const EWOULDBLOCK: core::ffi::c_int = 35;
#[cfg(not(target_os = "macos"))]
const EWOULDBLOCK: core::ffi::c_int = 11;

fn two_paths(
    env: *mut c_void, args: CallArgs, call: unsafe extern "C" fn(*const c_char, *const c_char) -> core::ffi::c_int,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let from = path_argument(env, args.get(0), native_exception)?;
    let to = path_argument(env, args.get(1), native_exception)?;
    let (from_bytes, to_bytes) = (c_path(env, from, native_exception)?, c_path(env, to, native_exception)?);
    checked(env, unsafe { call(from_bytes.data.cast(), to_bytes.data.cast()) }, None, native_exception)
}

fn one_path(
    env: *mut c_void, value: Value, native_exception: *mut c_void,
    call: impl FnOnce(*const c_char) -> core::ffi::c_int,
) -> RubyResult<Value> {
    let path = path_argument(env, value, native_exception)?;
    let file = c_path(env, path, native_exception)?;
    checked(env, call(file.data.cast()), Some(path), native_exception)
}

rust_call!(nat_rust_file_path, |env, _, args, ne| path_argument(env, args.get(0), ne));
rust_call!(nat_rust_file_stat, |env, _, args, ne| stat_object(env, args.get(0), true, false, false, ne));
rust_call!(nat_rust_file_lstat, |env, _, args, ne| stat_object(env, args.get(0), false, false, false, ne));
rust_call!(nat_rust_file_stat_quiet, |env, _, args, ne| stat_object(env, args.get(0), true, true, false, ne));
rust_call!(nat_rust_file_lstat_quiet, |env, _, args, ne| stat_object(env, args.get(0), false, true, false, ne));
rust_call!(nat_rust_file_object_stat, |env, _, args, ne| stat_object(env, args.get(0), true, false, true, ne));
rust_call!(nat_rust_file_object_stat_quiet, |env, _, args, ne| stat_object(env, args.get(0), true, true, true, ne));
rust_call!(nat_rust_file_string_stat_quiet, |env, _, args, ne| {
    if !unsafe { crate::object::is_string(args.get(0)) } {
        return crate::value::conversion_error(env, args.get(0), c"String", crate::value::ConversionError::Implicit, ne);
    }
    stat_object(env, args.get(0), true, true, false, ne)
});
rust_call!(nat_rust_file_open_stat, |env, receiver, _, ne| {
    if crate::send_with_arguments(env, receiver, c"closed?", &[], ne)?.is_truthy() {
        return crate::integer_methods::integer_error(env, c"IOError", c"closed stream", ne);
    }
    stat_object(env, receiver, true, false, true, ne)
});
rust_call!(nat_rust_file_access, |env, _, args, ne| {
    let path = path_argument(env, args.get(0), ne)?;
    let file = c_path(env, path, ne)?;
    let flags = if args.get(2).is_truthy() { AT_EACCESS } else { 0 };
    let mode = integer(args.get(1)) as core::ffi::c_int;
    Ok(Value::from_bool(unsafe { faccessat(AT_FDCWD, file.data.cast(), mode, flags) } == 0))
});
rust_call!(nat_rust_file_symlink, |env, _, args, ne| two_paths(env, args, symlink, ne));
rust_call!(nat_rust_file_rename, |env, _, args, ne| two_paths(env, args, rename, ne));
rust_call!(nat_rust_file_link, |env, _, args, ne| two_paths(env, args, link, ne));
rust_call!(nat_rust_file_mkfifo, |env, _, args, ne| {
    let mode = args.get(1);
    if !unsafe { crate::object::is_integer(mode) } {
        return crate::value::conversion_error(env, mode, c"Integer", crate::value::ConversionError::Implicit, ne);
    }
    let mode = integer(mode) as Mode;
    one_path(env, args.get(0), ne, |file| unsafe { mkfifo(file, mode) })
});
rust_call!(nat_rust_file_int, |env, _, args, ne| Ok(Value::from_fixnum(int_argument(env, args.get(0), ne)?)));
rust_call!(nat_rust_file_owner_id, |env, _, args, ne| Ok(Value::from_fixnum(owner_id(env, args.get(0), ne)? as i64)));
rust_call!(nat_rust_file_chmod, |env, _, args, ne| {
    let mode = integer(args.get(1)) as Mode;
    one_path(env, args.get(0), ne, |file| unsafe { chmod(file, mode) })
});
rust_call!(nat_rust_file_chown, |env, _, args, ne| {
    let (uid, gid) = (integer(args.get(1)) as u32, integer(args.get(2)) as u32);
    one_path(env, args.get(0), ne, |file| unsafe { chown(file, uid, gid) })
});
rust_call!(nat_rust_file_umask, |env, _, args, ne| file_umask(env, args.get(0), ne));
rust_call!(nat_rust_file_readlink, |env, _, args, ne| file_readlink(env, args.get(0), ne));
rust_call!(nat_rust_file_realpath, |env, _, args, ne| file_realpath(env, args.get(0), args.get(1), ne));
rust_call!(nat_rust_file_truncate, |env, _, args, ne| {
    let length = int_argument(env, args.get(1), ne)?;
    one_path(env, args.get(0), ne, |file| unsafe { truncate(file, length) })
});
rust_call!(nat_rust_file_unlink, |env, _, args, ne| one_path(env, args.get(0), ne, |file| unsafe { unlink(file) }));
rust_call!(nat_rust_file_utime, |env, _, args, ne| file_utime(env, args, ne));
rust_call!(nat_rust_file_fchmod, |env, receiver, args, ne| {
    let mode = int_argument(env, args.get(0), ne)? as Mode;
    let fd = file_descriptor(env, receiver, ne)?;
    checked(env, unsafe { fchmod(fd, mode) }, None, ne)
});
rust_call!(nat_rust_file_fchown, |env, receiver, args, ne| {
    let (uid, gid) = (owner_id(env, args.get(0), ne)?, owner_id(env, args.get(1), ne)?);
    let fd = file_descriptor(env, receiver, ne)?;
    checked(env, unsafe { fchown(fd, uid, gid) }, None, ne)
});
rust_call!(nat_rust_file_ftruncate, |env, receiver, args, ne| {
    let length = int_argument(env, args.get(0), ne)?;
    let fd = file_descriptor(env, receiver, ne)?;
    checked(env, unsafe { ftruncate(fd, length) }, None, ne)
});
rust_call!(nat_rust_file_flock, |env, receiver, args, ne| file_flock(env, receiver, args.get(0), ne));
rust_call!(nat_rust_file_stat_field, |_, receiver, args, ne| {
    let mut value = 0;
    if !unsafe { nat_file_stat_field(file_stat_buffer(receiver), integer(args.get(0)) as core::ffi::c_int, &mut value) } {
        return Ok(Value::NIL);
    }
    crate::integer_methods::box_integer_magnitude(value.unsigned_abs(), value < 0, ne)
});

// A File::Stat for an open descriptor, raising the errno on failure.
pub(crate) fn descriptor_stat(env: *mut c_void, fd: core::ffi::c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let result = stat_descriptor(Value::from_fixnum(fd as i64), native_exception)?;
    match result.as_fixnum() {
        Some(code) => raise_errno(env, None, code, native_exception),
        None => Ok(result),
    }
}

extern "C" {
    fn fdopen(fd: core::ffi::c_int, mode: *const c_char) -> *mut c_void;
    fn open(path: *const c_char, flags: core::ffi::c_int, ...) -> core::ffi::c_int;
    fn nat_rust_env_warn_message(env: *mut c_void, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

// File.new(path_or_fd, mode = nil, perm = 0666, **options).
unsafe fn file_initialize(
    env: *mut c_void, receiver: Value, args: crate::rust_method::MethodArgs, keywords: crate::rust_method::Keywords,
    block: *mut c_void, ne: *mut c_void,
) -> RubyResult<Value> {
    let mut options = crate::ioutil::empty_options();
    let kwargs = keywords.get(0).unwrap_or(Value::NIL);
    crate::ioutil::parse_open_options(env, args.get(1), kwargs, &mut options, ne)?;
    let permissions = if args.get(2).is_nil() { 0o666 } else { int_argument(env, args.get(2), ne)? };
    let target = args.get(0);
    if unsafe { crate::object::is_integer(target) } {
        let fd = int_argument(env, target, ne)? as core::ffi::c_int;
        let mode = if args.get(1).is_nil() {
            crate::format_start(c"r", ne)?
        } else {
            if !unsafe { crate::object::is_string(args.get(1)) } {
                return crate::value::conversion_error(env, args.get(1), c"String", crate::value::ConversionError::Implicit, ne);
            }
            args.get(1)
        };
        let mode = c_path(env, mode, ne)?;
        // fdopen checks that the descriptor allows the mode. The FILE is
        // never used or closed, so the descriptor stays with this File.
        if unsafe { fdopen(fd, mode.data.cast()) }.is_null() {
            let code = unsafe { errno_location().read() } as i64;
            return raise_errno(env, None, code, ne);
        }
        crate::io_object::set_descriptor(receiver, fd, None);
    } else {
        let path = path_argument(env, target, ne)?;
        let file = c_path(env, path, ne)?;
        let fd = unsafe { open(file.data.cast(), options.flags, permissions as core::ffi::c_uint) };
        if fd == -1 {
            let code = unsafe { errno_location().read() } as i64;
            return raise_errno(env, Some(path), code, ne);
        }
        crate::io_object::set_descriptor(receiver, fd, Some(path));
    }
    crate::io_object::set_open_state(receiver, options.flags);
    let external = if options.external_encoding.is_null() { Value::NIL } else { Value::from_bits(options.external_encoding as u64) };
    let internal = if options.internal_encoding.is_null() { Value::NIL } else { Value::from_bits(options.internal_encoding as u64) };
    crate::io_object::set_encoding(env, receiver, Some(external), Some(internal), ne)?;
    if !block.is_null() {
        let message = crate::format_start(c"File::new() does not take block; use File::open() instead", ne)?;
        let mut detail = 0;
        let status = unsafe { nat_rust_env_warn_message(env, message, ne, &mut detail) };
        crate::read_outcome(status, detail)?;
    }
    Ok(Value::NIL)
}

fn absolute_path(env: *mut c_void, path: Value, directory: Value, ne: *mut c_void) -> RubyResult<Value> {
    let path = path_argument(env, path, ne)?;
    let (bytes, length) = bytes_of(path.to_bits() as *mut c_void);
    if length > 0 && at(bytes, 0) == b'/' {
        return Ok(path);
    }
    if directory.is_nil() && length == 1 && at(bytes, 0) == b'~' {
        return Ok(path);
    }
    let directory = if directory.is_nil() {
        let dir = crate::top_level_constant(env, c"Dir", ne)?;
        crate::send_with_arguments(env, dir, c"pwd", &[], ne)?
    } else {
        directory
    };
    let file = crate::top_level_constant(env, c"File", ne)?;
    crate::send_with_arguments(env, file, c"join", &[directory, path], ne)
}

// File.expand_path(path, dir = nil). The path's encoding must match the
// default external encoding, or both must be ASCII-compatible.
pub(crate) fn expand_path_checked(env: *mut c_void, path: Value, directory: Value, ne: *mut c_void) -> RubyResult<Value> {
    let path = path_argument(env, path, ne)?;
    let directory = if directory.is_nil() { directory } else { path_argument(env, directory, ne)? };
    let encoding_class = crate::top_level_constant(env, c"Encoding", ne)?;
    let default_external = crate::send_with_arguments(env, encoding_class, c"default_external", &[], ne)?;
    let encoding = crate::send_with_arguments(env, path, c"encoding", &[], ne)?;
    let ascii_compatible = |encoding| crate::send_with_arguments(env, encoding, c"ascii_compatible?", &[], ne).map(|value| value.is_truthy());
    let compatible =
        default_external.to_bits() == encoding.to_bits() || (ascii_compatible(default_external)? && ascii_compatible(encoding)?);
    if !compatible {
        let message = crate::format_start(c"incompatible character encodings: ", ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, encoding, c"to_s", &[], ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" and ", ne)?], ne)?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, default_external, c"to_s", &[], ne)?], ne)?;
        let name = crate::value::intern_method_name(c"CompatibilityError", ne)?;
        let class = crate::send_with_arguments(env, encoding_class, c"const_get", &[name], ne)?;
        let exception = crate::send_with_arguments(env, class, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    let directory = if directory.is_nil() { core::ptr::null_mut() } else { directory.to_bits() as *mut c_void };
    expand_path(env, path.to_bits() as *mut c_void, directory, ne)
}

crate::rust_method::rust_method!(nat_rust_file_initialize, file_initialize);
crate::rust_method::rust_method!(nat_rust_file_absolute_path, |env, _, args, _, _, ne| absolute_path(env, args.get(0), args.get(1), ne));
crate::rust_method::rust_method!(nat_rust_file_expand_path, |env, _, args, _, _, ne| expand_path_checked(env, args.get(0), args.get(1), ne));

/// # Safety
///
/// The environment and values are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_file_expand_path_operation(
    env: *mut c_void, path: Value, directory: Value, ne: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(expand_path_checked(env, path, directory, ne), payload) }
}

crate::rust_method::rust_method!(nat_rust_file_stat_initialize, |env, object, args, _, _, ne| {
    extern "C" {
        fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    }
    let mut path = args.get(0);
    if !unsafe { crate::object::is_string(path) } && crate::responds_to(env, path, c"to_path", ne)? {
        path = crate::send_with_arguments(env, path, c"to_path", &[], ne)?;
    }
    if !unsafe { crate::object::is_string(path) } {
        return crate::implicit_conversion_error(env, path, c"String", ne);
    }
    let (bytes, length) = bytes_of(path.to_bits() as *mut c_void);
    let mut copy = Bytes::new();
    extend_raw(&mut copy, bytes, length);
    copy.push(0);
    let buffer = file_stat_buffer(object);
    if unsafe { stat(copy.data.cast(), buffer) } != 0 {
        let mut detail = 0;
        let status = unsafe { nat_rust_env_errno(env, ne, &mut detail) };
        return crate::read_value_outcome(status, detail);
    }
    Ok(object)
});

// A File::Stat is an object header followed by a struct stat, whose size
// file_stat_support.c reports. Rust lays the object out itself; there's no
// C++ class.
const FILE_STAT_BUFFER_OFFSET: usize = 48;
const FILE_STAT: core::ffi::c_int = 16;

fn file_stat_buffer(stat: Value) -> *mut c_void {
    (stat.to_bits() as *mut u8).wrapping_add(FILE_STAT_BUFFER_OFFSET).cast()
}

fn allocate_file_stat(klass: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let size = FILE_STAT_BUFFER_OFFSET.wrapping_add(unsafe { nat_file_stat_size() });
    let cell = crate::object::allocate_object(klass, FILE_STAT, size, native_exception)?;
    Ok(Value::from_bits(cell as u64))
}

fn new_file_stat(native_exception: *mut c_void) -> RubyResult<Value> {
    allocate_file_stat(unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::FileStat) }, native_exception)
}

/// File::Stat.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_file_stat(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_file_stat(klass.to_bits() as *mut c_void, native_exception), payload) }
}
