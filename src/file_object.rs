// File path computations.

use crate::{
    rust_call::{rust_call, CallArgs},
    value::{coerce_value, ValueConversion},
    array_packer::{pack_argument_error_status, pack_argument_error},
    byte_buffer::Bytes,
    string_object::allocate_sized_string,
    read_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};

extern "C" {
    fn strlen(text: *const c_char) -> usize;
}

const PATH_LIMIT: usize = 4096;

fn bytes_of(string: *mut c_void) -> alloc::vec::Vec<u8> {
    crate::string_object::string_to_vec(string)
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

fn push_current_directory(env: crate::env::EnvRef, output: &mut Bytes) -> RubyResult<()> {
    let mut buffer = [0 as c_char; PATH_LIMIT];
    if !crate::sys::getcwd(&mut buffer) {
        pack_argument_error(env, b"error expanding path")?;
    }
    extend_raw(output, buffer.as_ptr().cast(), unsafe { strlen(buffer.as_ptr()) });
    Ok(())
}

// Writes `path` with a leading `~` or `~user` replaced by the home directory.
fn push_expanded_tilde(
    env: crate::env::EnvRef, output: &mut Bytes, path: *const u8, length: usize, ) -> RubyResult<()> {
    if length == 0 || at(path, 0) != b'~' {
        extend_raw(output, path, length);
        return Ok(());
    }
    let mut user_length: usize = 0;
    while user_length.wrapping_add(1) < length && at(path, user_length.wrapping_add(1)) != b'/' {
        user_length = user_length.wrapping_add(1);
    }
    let mut found = false;
    let home = unsafe { crate::etc_module::nat_rust_home_directory(path.wrapping_add(1), user_length, &mut found) };
    if !found {
        let mut message = Bytes::new();
        message.extend(b"user ");
        extend_raw(&mut message, path.wrapping_add(1), user_length);
        message.extend(b" doesn't exist");
        let mut detail = 0;
        let status = unsafe {
            pack_argument_error_status(env, message.as_ptr().cast(), message.len(), &mut detail)
        };
        read_outcome(status, detail)?;
    }
    let home_length = unsafe { strlen(home) };
    if home_length == 0 || at(home.cast(), 0) != b'/' {
        pack_argument_error(env, b"non-absolute home")?;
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
    let root = output.len();
    while index < length {
        let start = index;
        while index < length && at(path, index) != b'/' {
            index = index.wrapping_add(1);
        }
        let size = index.wrapping_sub(start);
        let dot = size == 1 && at(path, start) == b'.';
        let parent = size == 2 && at(path, start) == b'.' && at(path, start.wrapping_add(1)) == b'.';
        if parent {
            let mut end = output.len();
            while end > root && at(output.as_ptr(), end.wrapping_sub(1)) != b'/' {
                end = end.wrapping_sub(1);
            }
            output.truncate(if end > root { end.wrapping_sub(1) } else { root });
        } else if size != 0 && !dot {
            if output.len() > root {
                output.push(b'/');
            }
            extend_raw(output, path.wrapping_add(start), size);
        }
        index = index.wrapping_add(1);
    }
}

fn expand_path(
    env: crate::env::EnvRef, path: *mut c_void, directory: *mut c_void, ) -> RubyResult<Value> {
    let path_bytes_copy = bytes_of(path); let (path_bytes, path_length) = (path_bytes_copy.as_ptr(), path_bytes_copy.len());
    let mut expanded = Bytes::new();
    push_expanded_tilde(env, &mut expanded, path_bytes, path_length)?;

    let relative = expanded.len() == 0 || at(expanded.as_ptr(), 0) != b'/';
    if relative && !directory.is_null() {
        let directory_bytes_copy = bytes_of(directory); let (directory_bytes, directory_length) = (directory_bytes_copy.as_ptr(), directory_bytes_copy.len());
        let mut joined = Bytes::new();
        extend_raw(&mut joined, directory_bytes, directory_length);
        if joined.last() != Some(b'/') {
            joined.push(b'/');
        }
        extend_raw(&mut joined, expanded.as_ptr(), expanded.len());
        expanded = Bytes::new();
        push_expanded_tilde(env, &mut expanded, joined.as_ptr(), joined.len())?;
    }

    let mut absolute = Bytes::new();
    if expanded.len() == 0 || at(expanded.as_ptr(), 0) != b'/' {
        push_current_directory(env, &mut absolute)?;
        if expanded.len() != 0 {
            absolute.push(b'/');
        }
    }
    extend_raw(&mut absolute, expanded.as_ptr(), expanded.len());

    let mut normalized = Bytes::new();
    push_normalized(&mut normalized, absolute.as_ptr(), absolute.len());
    if normalized.failed || absolute.failed || expanded.failed {
        return pack_argument_error(env, b"error expanding path");
    }

    let encoding = crate::string_object::string_encoding(path);
    let (string, bytes) = allocate_sized_string(normalized.len(), encoding)?;
    let mut index = 0;
    while index < normalized.len() {
        unsafe { bytes.wrapping_add(index).write(at(normalized.as_ptr(), index)) };
        index = index.wrapping_add(1);
    }
    Ok(string)
}

extern "C" {
    fn stat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn lstat(path: *const c_char, buffer: *mut c_void) -> core::ffi::c_int;
    fn fstat(fd: core::ffi::c_int, buffer: *mut c_void) -> core::ffi::c_int;
    fn nat_file_stat_size() -> usize;
    fn nat_file_stat_field(status: *const c_void, index: core::ffi::c_int, value: *mut i64) -> bool;
}

// Returns a new File::Stat, or the errno as an Integer.
fn stat_path(path: Value, follow: bool) -> RubyResult<Value> {
    let bytes_copy = bytes_of(path.to_bits() as *mut c_void); let (bytes, length) = (bytes_copy.as_ptr(), bytes_copy.len());
    let mut copy = Bytes::new();
    extend_raw(&mut copy, bytes, length);
    copy.push(0);
    let object = new_file_stat()?;
    let buffer = file_stat_buffer(object);
    let result = unsafe { if follow { stat(copy.as_ptr().cast(), buffer) } else { lstat(copy.as_ptr().cast(), buffer) } };
    if result != 0 {
        return Ok(Value::from_fixnum(crate::sys::errno() as i64));
    }
    Ok(object)
}

fn stat_descriptor(fd: Value) -> RubyResult<Value> {
    let object = new_file_stat()?;
    let buffer = file_stat_buffer(object);
    if unsafe { fstat(fd.as_fixnum().unwrap_or(-1) as core::ffi::c_int, buffer) } != 0 {
        return Ok(Value::from_fixnum(crate::sys::errno() as i64));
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
fn c_path(env: crate::env::EnvRef, path: Value) -> RubyResult<Bytes> {
    let bytes_copy = bytes_of(path.to_bits() as *mut c_void); let (bytes, length) = (bytes_copy.as_ptr(), bytes_copy.len());
    let mut copy = Bytes::new();
    let mut index = 0;
    while index < length {
        let byte = at(bytes, index);
        if byte == 0 {
            pack_argument_error(env, b"string contains null byte")?;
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

fn raise_errno(env: crate::env::EnvRef, path: Option<Value>, code: i64) -> RubyResult<Value> {
    let class = crate::top_level_constant(env, c"SystemCallError")?;
    let code = Value::from_fixnum(code);
    let exception = match path {
        Some(path) => crate::send_with_arguments(env, class, c"exception", &[path, code])?,
        None => crate::send_with_arguments(env, class, c"exception", &[code])?,
    };
    unsafe { crate::env::raise_prepared(env, exception.to_bits()) }
}

// nil on success, or raises the errno with the path.
fn checked(env: crate::env::EnvRef, result: core::ffi::c_int, path: Option<Value>) -> RubyResult<Value> {
    if result < 0 {
        let code = crate::sys::errno() as i64;
        return raise_errno(env, path, code);
    }
    Ok(Value::from_fixnum(0))
}

fn path_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    crate::dir_object::path_argument(env, value)
}

fn native_integer(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => crate::integer_methods::integer_error(env, c"RangeError", c"bignum too big to convert into 'long'"),
    }
}

// An Integer argument that must fit a C int, as MRI's NUM2INT checks.
fn int_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let number = native_integer(env, value)?;
    if number < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too small to convert to 'int'");
    }
    if number > i32::MAX as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'int'");
    }
    Ok(number)
}

// A uid or gid, where nil means "leave unchanged".
fn owner_id(env: crate::env::EnvRef, value: Value) -> RubyResult<u32> {
    if value.is_nil() {
        return Ok(u32::MAX);
    }
    let number = native_integer(env, value)?;
    if number < i32::MIN as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too small to convert to 'unsigned int'");
    }
    if number > u32::MAX as i64 {
        return crate::integer_methods::integer_error(env, c"RangeError", c"integer too big to convert to 'unsigned int'");
    }
    Ok(number as u32)
}

// A File::Stat for a path or, when `allow_io` is set, an IO-like object.
// On failure, returns nil when `quiet` is set and raises otherwise.
fn stat_object(
    env: crate::env::EnvRef, target: Value, follow: bool, quiet: bool, allow_io: bool, ) -> RubyResult<Value> {
    if allow_io && crate::responds_to(env, target, c"to_io")? {
        let io = crate::send_with_arguments(env, target, c"to_io", &[])?;
        let fd = crate::send_with_arguments(env, io, c"fileno", &[])?;
        let result = stat_descriptor(fd)?;
        return match result.as_fixnum() {
            Some(_) if quiet => Ok(Value::NIL),
            Some(code) => raise_errno(env, None, code),
            None => Ok(result),
        };
    }
    let path = path_argument(env, target)?;
    let result = stat_path(path, follow)?;
    match result.as_fixnum() {
        Some(_) if quiet => Ok(Value::NIL),
        Some(code) => raise_errno(env, Some(path), code),
        None => Ok(result),
    }
}

fn file_descriptor(env: crate::env::EnvRef, file: Value) -> RubyResult<core::ffi::c_int> {
    let fd = crate::send_with_arguments(env, file, c"fileno", &[])?;
    Ok(fd.as_fixnum().unwrap_or(-1) as core::ffi::c_int)
}

fn utf8_string(bytes: *const u8, length: usize) -> RubyResult<Value> {
    unsafe { crate::string_object::string_from_bytes(bytes, length, crate::string_object::utf8_encoding()) }
}

fn file_umask(env: crate::env::EnvRef, mask: Value) -> RubyResult<Value> {
    if mask.is_nil() {
        let current = unsafe { umask(0) };
        unsafe { umask(current) };
        return Ok(Value::from_fixnum(current as i64));
    }
    let mask = int_argument(env, mask)?;
    Ok(Value::from_fixnum(unsafe { umask(mask as Mode) } as i64))
}

fn file_readlink(env: crate::env::EnvRef, path: Value) -> RubyResult<Value> {
    let path = path_argument(env, path)?;
    let file = c_path(env, path)?;
    let mut buffer = [0 as c_char; LINK_LIMIT];
    let size = unsafe { readlink(file.as_ptr().cast(), buffer.as_mut_ptr(), LINK_LIMIT) };
    if size < 0 {
        return checked(env, -1, Some(path));
    }
    utf8_string(buffer.as_ptr().cast(), size as usize)
}

fn file_realpath(env: crate::env::EnvRef, path: Value, directory: Value) -> RubyResult<Value> {
    let mut path = path_argument(env, path)?;
    if !directory.is_nil() {
        let directory = path_argument(env, directory)?;
        let joined = crate::send_with_arguments(env, directory, c"+", &[crate::format_start(c"/")?])?;
        path = crate::send_with_arguments(env, joined, c"+", &[path])?;
    }
    let file = c_path(env, path)?;
    let resolved = unsafe { realpath(file.as_ptr().cast(), core::ptr::null_mut()) };
    if resolved.is_null() {
        return checked(env, -1, Some(path));
    }
    let string = utf8_string(resolved.cast(), unsafe { strlen(resolved) });
    unsafe { free(resolved.cast()) };
    string
}

fn file_utime(env: crate::env::EnvRef, args: CallArgs) -> RubyResult<Value> {
    let path = path_argument(env, args.get(0))?;
    let file = c_path(env, path)?;
    let times = [
        TimeValue { seconds: integer(args.get(1)), microseconds: integer(args.get(2)) as core::ffi::c_long },
        TimeValue { seconds: integer(args.get(3)), microseconds: integer(args.get(4)) as core::ffi::c_long },
    ];
    let result = unsafe {
        if args.get(5).is_truthy() { utimes(file.as_ptr().cast(), times.as_ptr()) } else { lutimes(file.as_ptr().cast(), times.as_ptr()) }
    };
    checked(env, result, Some(path))
}

fn file_flock(env: crate::env::EnvRef, file: Value, operation: Value) -> RubyResult<Value> {
    let operation = native_integer(env, operation)? as core::ffi::c_int;
    let fd = file_descriptor(env, file)?;
    loop {
        if unsafe { flock(fd, operation) } == 0 {
            return Ok(Value::from_fixnum(0));
        }
        let code = crate::sys::errno();
        if code == EWOULDBLOCK {
            return Ok(Value::from_bool(false));
        }
        if code != EINTR {
            return raise_errno(env, None, code as i64);
        }
    }
}

const EINTR: core::ffi::c_int = 4;
#[cfg(target_os = "macos")]
const EWOULDBLOCK: core::ffi::c_int = 35;
#[cfg(not(target_os = "macos"))]
const EWOULDBLOCK: core::ffi::c_int = 11;

fn two_paths(
    env: crate::env::EnvRef, args: CallArgs, call: unsafe extern "C" fn(*const c_char, *const c_char) -> core::ffi::c_int,
    ) -> RubyResult<Value> {
    let from = path_argument(env, args.get(0))?;
    let to = path_argument(env, args.get(1))?;
    let (from_bytes, to_bytes) = (c_path(env, from)?, c_path(env, to)?);
    checked(env, unsafe { call(from_bytes.as_ptr().cast(), to_bytes.as_ptr().cast()) }, None)
}

fn one_path(
    env: crate::env::EnvRef, value: Value, call: impl FnOnce(*const c_char) -> core::ffi::c_int,
) -> RubyResult<Value> {
    let path = path_argument(env, value)?;
    let file = c_path(env, path)?;
    checked(env, call(file.as_ptr().cast()), Some(path))
}

rust_call!(nat_rust_file_path, |env, _, args| path_argument(env, args.get(0)));
rust_call!(nat_rust_file_stat, |env, _, args| stat_object(env, args.get(0), true, false, false));
rust_call!(nat_rust_file_lstat, |env, _, args| stat_object(env, args.get(0), false, false, false));
rust_call!(nat_rust_file_stat_quiet, |env, _, args| stat_object(env, args.get(0), true, true, false));
rust_call!(nat_rust_file_lstat_quiet, |env, _, args| stat_object(env, args.get(0), false, true, false));
rust_call!(nat_rust_file_object_stat, |env, _, args| stat_object(env, args.get(0), true, false, true));
rust_call!(nat_rust_file_object_stat_quiet, |env, _, args| stat_object(env, args.get(0), true, true, true));
rust_call!(nat_rust_file_string_stat_quiet, |env, _, args| {
    if !crate::object::is_string(args.get(0)) {
        return crate::value::conversion_error(env, args.get(0), c"String", crate::value::ConversionError::Implicit);
    }
    stat_object(env, args.get(0), true, true, false)
});
rust_call!(nat_rust_file_open_stat, |env, receiver, _| {
    if crate::send_with_arguments(env, receiver, c"closed?", &[])?.is_truthy() {
        return crate::integer_methods::integer_error(env, c"IOError", c"closed stream");
    }
    stat_object(env, receiver, true, false, true)
});
rust_call!(nat_rust_file_access, |env, _, args| {
    let path = path_argument(env, args.get(0))?;
    let file = c_path(env, path)?;
    let flags = if args.get(2).is_truthy() { AT_EACCESS } else { 0 };
    let mode = integer(args.get(1)) as core::ffi::c_int;
    Ok(Value::from_bool(unsafe { faccessat(AT_FDCWD, file.as_ptr().cast(), mode, flags) } == 0))
});
rust_call!(nat_rust_file_symlink, |env, _, args| two_paths(env, args, symlink));
rust_call!(nat_rust_file_rename, |env, _, args| two_paths(env, args, rename));
rust_call!(nat_rust_file_link, |env, _, args| two_paths(env, args, link));
rust_call!(nat_rust_file_mkfifo, |env, _, args| {
    let mode = args.get(1);
    if !crate::object::is_integer(mode) {
        return crate::value::conversion_error(env, mode, c"Integer", crate::value::ConversionError::Implicit);
    }
    let mode = integer(mode) as Mode;
    one_path(env, args.get(0), |file| unsafe { mkfifo(file, mode) })
});
rust_call!(nat_rust_file_int, |env, _, args| Ok(Value::from_fixnum(int_argument(env, args.get(0))?)));
rust_call!(nat_rust_file_owner_id, |env, _, args| Ok(Value::from_fixnum(owner_id(env, args.get(0))? as i64)));
rust_call!(nat_rust_file_chmod, |env, _, args| {
    let mode = integer(args.get(1)) as Mode;
    one_path(env, args.get(0), |file| unsafe { chmod(file, mode) })
});
rust_call!(nat_rust_file_chown, |env, _, args| {
    let (uid, gid) = (integer(args.get(1)) as u32, integer(args.get(2)) as u32);
    one_path(env, args.get(0), |file| unsafe { chown(file, uid, gid) })
});
rust_call!(nat_rust_file_umask, |env, _, args| file_umask(env, args.get(0)));
rust_call!(nat_rust_file_readlink, |env, _, args| file_readlink(env, args.get(0)));
rust_call!(nat_rust_file_realpath, |env, _, args| file_realpath(env, args.get(0), args.get(1)));
rust_call!(nat_rust_file_truncate, |env, _, args| {
    let length = int_argument(env, args.get(1))?;
    one_path(env, args.get(0), |file| unsafe { truncate(file, length) })
});
rust_call!(nat_rust_file_unlink, |env, _, args| one_path(env, args.get(0), |file| unsafe { unlink(file) }));
rust_call!(nat_rust_file_utime, |env, _, args| file_utime(env, args));
rust_call!(nat_rust_file_fchmod, |env, receiver, args| {
    let mode = int_argument(env, args.get(0))? as Mode;
    let fd = file_descriptor(env, receiver)?;
    checked(env, unsafe { fchmod(fd, mode) }, None)
});
rust_call!(nat_rust_file_fchown, |env, receiver, args| {
    let (uid, gid) = (owner_id(env, args.get(0))?, owner_id(env, args.get(1))?);
    let fd = file_descriptor(env, receiver)?;
    checked(env, unsafe { fchown(fd, uid, gid) }, None)
});
rust_call!(nat_rust_file_ftruncate, |env, receiver, args| {
    let length = int_argument(env, args.get(0))?;
    let fd = file_descriptor(env, receiver)?;
    checked(env, unsafe { ftruncate(fd, length) }, None)
});
rust_call!(nat_rust_file_flock, |env, receiver, args| file_flock(env, receiver, args.get(0)));
rust_call!(nat_rust_file_stat_field, |_, receiver, args| {
    let mut value = 0;
    if !unsafe { nat_file_stat_field(file_stat_buffer(receiver), integer(args.get(0)) as core::ffi::c_int, &mut value) } {
        return Ok(Value::NIL);
    }
    crate::integer_methods::box_integer_magnitude(value.unsigned_abs(), value < 0)
});

// A File::Stat for an open descriptor, raising the errno on failure.
pub(crate) fn descriptor_stat(env: crate::env::EnvRef, fd: core::ffi::c_int) -> RubyResult<Value> {
    let result = stat_descriptor(Value::from_fixnum(fd as i64))?;
    match result.as_fixnum() {
        Some(code) => raise_errno(env, None, code),
        None => Ok(result),
    }
}

extern "C" {
    fn fdopen(fd: core::ffi::c_int, mode: *const c_char) -> *mut c_void;
    fn open(path: *const c_char, flags: core::ffi::c_int, ...) -> core::ffi::c_int;
}

// File.new(path_or_fd, mode = nil, perm = 0666, **options).
fn file_initialize(
    env: crate::env::EnvRef, receiver: Value, args: crate::rust_method::MethodArgs, keywords: crate::rust_method::Keywords,
    block: crate::Block<'_>, ) -> RubyResult<Value> {
    let mut options = crate::ioutil::empty_options();
    let kwargs = keywords.get(0).unwrap_or(Value::NIL);
    crate::ioutil::parse_open_options(env, args.get(1), kwargs, &mut options)?;
    let permissions = if args.get(2).is_nil() { 0o666 } else { int_argument(env, args.get(2))? };
    let target = args.get(0);
    if crate::object::is_integer(target) {
        let fd = int_argument(env, target)? as core::ffi::c_int;
        let mode = if args.get(1).is_nil() {
            crate::format_start(c"r")?
        } else {
            if !crate::object::is_string(args.get(1)) {
                return crate::value::conversion_error(env, args.get(1), c"String", crate::value::ConversionError::Implicit);
            }
            args.get(1)
        };
        let mode = c_path(env, mode)?;
        // fdopen checks that the descriptor allows the mode. The FILE is
        // never used or closed, so the descriptor stays with this File.
        if unsafe { fdopen(fd, mode.as_ptr().cast()) }.is_null() {
            let code = crate::sys::errno() as i64;
            return raise_errno(env, None, code);
        }
        crate::io_object::set_descriptor(receiver, fd, None);
    } else {
        let path = path_argument(env, target)?;
        let file = c_path(env, path)?;
        let fd = unsafe { open(file.as_ptr().cast(), options.flags, permissions as core::ffi::c_uint) };
        if fd == -1 {
            let code = crate::sys::errno() as i64;
            return raise_errno(env, Some(path), code);
        }
        crate::io_object::set_descriptor(receiver, fd, Some(path));
    }
    crate::io_object::set_open_state(receiver, options.flags);
    let external = if options.external_encoding.is_null() { Value::NIL } else { Value::from_bits(options.external_encoding as u64) };
    let internal = if options.internal_encoding.is_null() { Value::NIL } else { Value::from_bits(options.internal_encoding as u64) };
    crate::io_object::set_encoding(env, receiver, Some(external), Some(internal))?;
    if !block.is_null() {
        let message = crate::format_start(c"File::new() does not take block; use File::open() instead")?;
        let mut detail = 0;
        let status = unsafe { crate::errors::nat_rust_env_warn_message(env, message, &mut detail) };
        crate::read_outcome(status, detail)?;
    }
    Ok(Value::NIL)
}

fn absolute_path(env: crate::env::EnvRef, path: Value, directory: Value) -> RubyResult<Value> {
    let path = path_argument(env, path)?;
    let bytes_copy = bytes_of(path.to_bits() as *mut c_void); let (bytes, length) = (bytes_copy.as_ptr(), bytes_copy.len());
    if length > 0 && at(bytes, 0) == b'/' {
        return Ok(path);
    }
    if directory.is_nil() && length == 1 && at(bytes, 0) == b'~' {
        return Ok(path);
    }
    let directory = if directory.is_nil() {
        let dir = crate::top_level_constant(env, c"Dir")?;
        crate::send_with_arguments(env, dir, c"pwd", &[])?
    } else {
        directory
    };
    let file = crate::top_level_constant(env, c"File")?;
    crate::send_with_arguments(env, file, c"join", &[directory, path])
}

// File.expand_path(path, dir = nil). The path's encoding must match the
// default external encoding, or both must be ASCII-compatible.
pub(crate) fn expand_path_checked(env: crate::env::EnvRef, path: Value, directory: Value) -> RubyResult<Value> {
    let path = path_argument(env, path)?;
    let directory = if directory.is_nil() { directory } else { path_argument(env, directory)? };
    let encoding_class = crate::top_level_constant(env, c"Encoding")?;
    let default_external = crate::send_with_arguments(env, encoding_class, c"default_external", &[])?;
    let encoding = crate::send_with_arguments(env, path, c"encoding", &[])?;
    let ascii_compatible = |encoding| crate::send_with_arguments(env, encoding, c"ascii_compatible?", &[]).map(|value| value.is_truthy());
    let compatible =
        default_external.to_bits() == encoding.to_bits() || (ascii_compatible(default_external)? && ascii_compatible(encoding)?);
    if !compatible {
        let message = crate::format_start(c"incompatible character encodings: ")?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, encoding, c"to_s", &[])?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::format_start(c" and ")?])?;
        crate::send_with_arguments(env, message, c"<<", &[crate::send_with_arguments(env, default_external, c"to_s", &[])?])?;
        let name = crate::value::intern_method_name(c"CompatibilityError")?;
        let class = crate::send_with_arguments(env, encoding_class, c"const_get", &[name])?;
        let exception = crate::send_with_arguments(env, class, c"new", &[message])?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits()) };
    }
    let directory = if directory.is_nil() { core::ptr::null_mut() } else { directory.to_bits() as *mut c_void };
    expand_path(env, path.to_bits() as *mut c_void, directory)
}

crate::rust_method::rust_method!(nat_rust_file_initialize, file_initialize);
crate::rust_method::rust_method!(nat_rust_file_absolute_path, |env, _, args, _, _| absolute_path(env, args.get(0), args.get(1)));
crate::rust_method::rust_method!(nat_rust_file_expand_path, |env, _, args, _, _| expand_path_checked(env, args.get(0), args.get(1)));

pub(crate) fn nat_rust_file_expand_path_operation(
    env: crate::env::EnvRef, path: Value, directory: Value) -> RubyResult<Value> {
    expand_path_checked(env, path, directory)
}

crate::rust_method::rust_method!(nat_rust_file_stat_initialize, |env, object, args, _, _| {
    let mut path = args.get(0);
    if !crate::object::is_string(path) && crate::responds_to(env, path, c"to_path")? {
        path = crate::send_with_arguments(env, path, c"to_path", &[])?;
    }
    if !crate::object::is_string(path) {
        return crate::implicit_conversion_error(env, path, c"String");
    }
    let bytes_copy = bytes_of(path.to_bits() as *mut c_void); let (bytes, length) = (bytes_copy.as_ptr(), bytes_copy.len());
    let mut copy = Bytes::new();
    extend_raw(&mut copy, bytes, length);
    copy.push(0);
    let buffer = file_stat_buffer(object);
    if unsafe { stat(copy.as_ptr().cast(), buffer) } != 0 {
        let mut detail = 0;
        let status = unsafe { crate::errors::nat_rust_env_errno(env, &mut detail) };
        return crate::read_value_outcome(status, detail);
    }
    Ok(object)
});

// A File::Stat is an object header followed by a struct stat, whose size
// file_stat_support.c reports.
#[repr(C)]
struct FileStatObject {
    base: crate::object::RObject,
    buffer: [u64; 0],
}

unsafe impl crate::object::ObjectType for FileStatObject {
    const TYPE: core::ffi::c_int = FILE_STAT;
}

const _: () = assert!(core::mem::offset_of!(FileStatObject, buffer) == 48);
const FILE_STAT: core::ffi::c_int = 16;

fn file_stat_buffer(stat: Value) -> *mut c_void {
    let Some(object) = crate::object::Gc::<FileStatObject>::from_value_of_types(stat, &[FILE_STAT]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).buffer) as *mut c_void }
}

fn allocate_file_stat(klass: *mut c_void) -> RubyResult<Value> {
    let size = core::mem::offset_of!(FileStatObject, buffer).wrapping_add(unsafe { nat_file_stat_size() });
    let cell = crate::object::allocate_object(klass, FILE_STAT, size)?;
    Ok(Value::from_bits(cell as u64))
}

fn new_file_stat() -> RubyResult<Value> {
    allocate_file_stat(crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::FileStat))
}

/// File::Stat.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_construct_file_stat(klass: Value, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_file_stat(klass.to_bits() as *mut c_void), payload) }
}
