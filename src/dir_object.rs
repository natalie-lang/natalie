// Directory primitives behind src/dir.rb. The DIR handle, path, and
// encoding live in the C++ DirObject so the collector can see them.

use crate::{
    array_packer::pack_argument_error_status,
    rust_call::rust_call,
    integer_methods::integer_error,
    read_value_outcome,
    string_object::{string_from_bytes, utf8_encoding},
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_long, c_void};

#[cfg(target_os = "macos")]
const NAME_OFFSET: usize = 21;
#[cfg(not(target_os = "macos"))]
const NAME_OFFSET: usize = 19;

#[cfg(target_os = "macos")]
type Mode = u16;
#[cfg(not(target_os = "macos"))]
type Mode = u32;

const PATH_LIMIT: usize = 4096;

extern "C" {
    fn opendir(path: *const c_char) -> *mut c_void;
    fn closedir(directory: *mut c_void) -> c_int;
    fn readdir(directory: *mut c_void) -> *const u8;
    fn telldir(directory: *mut c_void) -> c_long;
    fn seekdir(directory: *mut c_void, position: c_long);
    fn rewinddir(directory: *mut c_void);
    fn dirfd(directory: *mut c_void) -> c_int;
    fn chroot(path: *const c_char) -> c_int;
    fn mkdir(path: *const c_char, mode: Mode) -> c_int;
    fn rmdir(path: *const c_char) -> c_int;
    fn chdir(path: *const c_char) -> c_int;
    fn getcwd(buffer: *mut c_char, size: usize) -> *mut c_char;
    fn strlen(text: *const c_char) -> usize;
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_home_directory(user: *const u8, length: usize, found: *mut bool) -> *const c_char;
}

fn errno_error(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_errno(env, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn zero_or_errno(env: *mut c_void, result: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    if result < 0 {
        return errno_error(env, native_exception);
    }
    Ok(Value::from_fixnum(0))
}

// A NUL-terminated copy of a String, rejecting embedded NUL bytes.
fn c_path(env: *mut c_void, path: Value, native_exception: *mut c_void) -> RubyResult<crate::byte_buffer::Bytes> {
    let path = coerce_value(env, path, ValueConversion::String, native_exception)?;
    let pointer = path.to_bits() as *mut c_void;
    let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
    let mut copy = crate::byte_buffer::Bytes::new();
    let mut index = 0;
    while index < length {
        let byte = unsafe { bytes.wrapping_add(index).read() };
        if byte == 0 {
            let message = b"path name contains null byte";
            let mut detail = 0;
            let status = unsafe {
                pack_argument_error_status(env, message.as_ptr().cast(), message.len(), native_exception, &mut detail)
            };
            read_value_outcome(status, detail)?;
        }
        copy.push(byte);
        index = index.wrapping_add(1);
    }
    copy.push(0);
    Ok(copy)
}

fn open_handle(env: *mut c_void, directory: Value, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    let handle = unsafe { dir_handle(directory).read() };
    if handle.is_null() {
        return integer_error(env, c"IOError", c"closed directory", native_exception);
    }
    Ok(handle)
}

fn c_string(text: *const c_char, native_exception: *mut c_void) -> RubyResult<Value> {
    string_from_bytes(text.cast(), unsafe { strlen(text) }, utf8_encoding(), native_exception)
}

enum DirOperation {
    Open,
    Read,
    Tell,
    Rewind,
    Seek,
    Close,
    Fileno,
    Path,
    Chroot,
    Mkdir,
    Rmdir,
    Pwd,
    Chdir,
    Home,
    PathArgument,
}

fn operate(
    env: *mut c_void, receiver: Value, operation: DirOperation, first: Value, second: Value,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    use DirOperation::*;
    match operation {
        PathArgument => path_argument(env, first, native_exception),
        Open => {
            let first = path_argument(env, first, native_exception)?;
            let first = crate::send_with_arguments(env, first, c"dup", &[], native_exception)?;
            let path = c_path(env, first, native_exception)?;
            let handle = unsafe { opendir(path.data.cast()) };
            if handle.is_null() {
                return errno_error(env, native_exception);
            }
            let slot = unsafe { dir_handle(receiver) };
            let previous = unsafe { slot.read() };
            if !previous.is_null() {
                unsafe { closedir(previous) };
            }
            unsafe {
                slot.write(handle);
                let state = dir_state(receiver);
                (*state).path = first;
                (*state).encoding = second.to_bits() as *mut c_void;
            }
            Ok(receiver)
        }
        Read => {
            let handle = open_handle(env, receiver, native_exception)?;
            let entry = unsafe { readdir(handle) };
            if entry.is_null() {
                return Ok(Value::NIL);
            }
            let name = entry.wrapping_add(NAME_OFFSET);
            let length = unsafe { strlen(name.cast()) };
            string_from_bytes(name, length, unsafe { (*dir_state(receiver)).encoding }, native_exception)
        }
        Tell => {
            let handle = open_handle(env, receiver, native_exception)?;
            Ok(Value::from_fixnum(unsafe { telldir(handle) } as i64))
        }
        Rewind => {
            let handle = open_handle(env, receiver, native_exception)?;
            unsafe { rewinddir(handle) };
            Ok(receiver)
        }
        Seek => {
            let handle = open_handle(env, receiver, native_exception)?;
            let position = coerce_value(env, first, ValueConversion::Integer, native_exception)?;
            unsafe { seekdir(handle, position.as_fixnum().unwrap_or(0) as c_long) };
            Ok(position)
        }
        Close => {
            let slot = unsafe { dir_handle(receiver) };
            let handle = unsafe { slot.read() };
            if !handle.is_null() {
                unsafe {
                    closedir(handle);
                    slot.write(core::ptr::null_mut());
                }
            }
            Ok(Value::NIL)
        }
        Fileno => {
            let handle = open_handle(env, receiver, native_exception)?;
            Ok(Value::from_fixnum(unsafe { dirfd(handle) } as i64))
        }
        Path => Ok(unsafe { (*dir_state(receiver)).path }),
        Chroot => {
            let path = c_path(env, path_argument(env, first, native_exception)?, native_exception)?;
            zero_or_errno(env, unsafe { chroot(path.data.cast()) }, native_exception)
        }
        Mkdir => {
            let path = c_path(env, path_argument(env, first, native_exception)?, native_exception)?;
            let mode = coerce_value(env, second, ValueConversion::Integer, native_exception)?;
            let mode = mode.as_fixnum().unwrap_or(0o777) as Mode;
            zero_or_errno(env, unsafe { mkdir(path.data.cast(), mode) }, native_exception)
        }
        Rmdir => {
            let path = c_path(env, path_argument(env, first, native_exception)?, native_exception)?;
            zero_or_errno(env, unsafe { rmdir(path.data.cast()) }, native_exception)
        }
        Pwd => {
            let mut buffer = [0 as c_char; PATH_LIMIT];
            if unsafe { getcwd(buffer.as_mut_ptr(), PATH_LIMIT) }.is_null() {
                return errno_error(env, native_exception);
            }
            c_string(buffer.as_ptr(), native_exception)
        }
        Chdir => {
            let path = c_path(env, path_argument(env, first, native_exception)?, native_exception)?;
            zero_or_errno(env, unsafe { chdir(path.data.cast()) }, native_exception)
        }
        Home => {
            let (bytes, length) = if first.is_nil() {
                (core::ptr::null(), 0)
            } else {
                let pointer = first.to_bits() as *mut c_void;
                unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
            };
            let mut found = false;
            let home = unsafe { nat_rust_home_directory(bytes, length, &mut found) };
            if !found {
                return Ok(Value::NIL);
            }
            c_string(home, native_exception)
        }
    }
}

// A path argument as MRI converts one: `to_path` first, then `to_str`.
pub(crate) fn path_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut value = value;
    if !unsafe { crate::object::is_string(value) } && crate::responds_to(env, value, c"to_path", native_exception)? {
        value = crate::send_with_arguments(env, value, c"to_path", &[], native_exception)?;
    }
    coerce_value(env, value, ValueConversion::String, native_exception)
}

rust_call!(nat_rust_dir_open, |env, receiver, args, ne| operate(env, receiver, DirOperation::Open, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_read, |env, receiver, args, ne| operate(env, receiver, DirOperation::Read, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_tell, |env, receiver, args, ne| operate(env, receiver, DirOperation::Tell, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_rewind, |env, receiver, args, ne| operate(env, receiver, DirOperation::Rewind, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_seek, |env, receiver, args, ne| operate(env, receiver, DirOperation::Seek, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_close, |env, receiver, args, ne| operate(env, receiver, DirOperation::Close, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_fileno, |env, receiver, args, ne| operate(env, receiver, DirOperation::Fileno, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_get_path, |env, receiver, args, ne| operate(env, receiver, DirOperation::Path, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_chroot, |env, receiver, args, ne| operate(env, receiver, DirOperation::Chroot, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_mkdir, |env, receiver, args, ne| operate(env, receiver, DirOperation::Mkdir, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_rmdir, |env, receiver, args, ne| operate(env, receiver, DirOperation::Rmdir, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_pwd, |env, receiver, args, ne| operate(env, receiver, DirOperation::Pwd, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_chdir, |env, receiver, args, ne| operate(env, receiver, DirOperation::Chdir, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_home, |env, receiver, args, ne| operate(env, receiver, DirOperation::Home, args.get(0), args.get(1), ne));
rust_call!(nat_rust_dir_path_argument, |env, receiver, args, ne| operate(env, receiver, DirOperation::PathArgument, args.get(0), args.get(1), ne));

// A Dir is an object header followed by this state. Rust lays the object
// out itself; there's no C++ class.
#[repr(C)]
struct DirState {
    handle: *mut c_void,
    path: Value,
    encoding: *mut c_void,
}

const DIR_STATE_OFFSET: usize = 48;
const DIR_SIZE: usize = DIR_STATE_OFFSET + core::mem::size_of::<DirState>();
const DIR: c_int = 6;

fn dir_state(directory: Value) -> *mut DirState {
    (directory.to_bits() as *mut u8).wrapping_add(DIR_STATE_OFFSET).cast()
}

unsafe fn dir_handle(directory: Value) -> *mut *mut c_void {
    unsafe { &raw mut (*dir_state(directory)).handle }
}

/// Dir.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_dir(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, DIR, DIR_SIZE, native_exception).map(|cell| {
        let directory = Value::from_bits(cell as u64);
        unsafe { (*dir_state(directory)).path = Value::NIL };
        directory
    });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = unsafe { &*dir_state(Value::from_bits(object as u64)) };
    let status = unsafe { crate::nat_rust_visit_value(visitor, state.path, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(state.encoding as u64), native_exception, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let state = unsafe { &mut *dir_state(Value::from_bits(object as u64)) };
    if !state.handle.is_null() {
        unsafe { closedir(state.handle) };
        state.handle = core::ptr::null_mut();
    }
}
