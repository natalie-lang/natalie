// Directory primitives behind src/dir.rb.

use crate::{
    integer_methods::integer_error,
    rust_call::rust_call,
    string_object::{string_from_slice, utf8_encoding},
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_long, c_void};

#[cfg(target_os = "macos")]
type Mode = u16;
#[cfg(not(target_os = "macos"))]
type Mode = u32;

const PATH_LIMIT: usize = 4096;

extern "C" {
    fn opendir(path: *const c_char) -> *mut c_void;
    fn closedir(directory: *mut c_void) -> c_int;
    fn nat_dir_read(directory: *mut c_void, kind: *mut *const c_char) -> *const c_char;
    fn telldir(directory: *mut c_void) -> c_long;
    fn seekdir(directory: *mut c_void, position: c_long);
    fn rewinddir(directory: *mut c_void);
    fn dirfd(directory: *mut c_void) -> c_int;
    fn chroot(path: *const c_char) -> c_int;
    fn mkdir(path: *const c_char, mode: Mode) -> c_int;
    fn rmdir(path: *const c_char) -> c_int;
    fn chdir(path: *const c_char) -> c_int;
}

fn errno_error(env: crate::env::EnvRef) -> RubyResult<Value> {
    crate::errors::raise_last_errno(env)
}

fn zero_or_errno(env: crate::env::EnvRef, result: c_int) -> RubyResult<Value> {
    if result < 0 {
        return errno_error(env);
    }
    Ok(Value::from_fixnum(0))
}

// A NUL-terminated copy of a String, rejecting embedded NUL bytes.
fn c_path(env: crate::env::EnvRef, path: Value) -> RubyResult<crate::byte_buffer::Bytes> {
    let path = coerce_value(env, path, ValueConversion::String)?;
    crate::ioutil::path_c_string(env, path)
}

fn open_handle(env: crate::env::EnvRef, directory: Value) -> RubyResult<*mut c_void> {
    let handle = unsafe { dir_handle(directory).read() };
    if handle.is_null() {
        return integer_error(env, c"IOError", c"closed directory");
    }
    Ok(handle)
}

enum DirOperation {
    Open,
    Read,
    Scan,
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

fn operate(env: crate::env::EnvRef, receiver: Value, operation: DirOperation, first: Value, second: Value) -> RubyResult<Value> {
    use DirOperation::*;
    match operation {
        PathArgument => path_argument(env, first),
        Open => {
            let first = path_argument(env, first)?;
            let first = crate::send_with_arguments(env, first, c"dup", &[])?;
            let path = c_path(env, first)?;
            let handle = unsafe { opendir(path.as_ptr().cast()) };
            if handle.is_null() {
                return errno_error(env);
            }
            let slot = dir_handle(receiver);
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
        Read | Scan => {
            let handle = open_handle(env, receiver)?;
            let mut kind = core::ptr::null();
            let output = if matches!(operation, Scan) { &raw mut kind } else { core::ptr::null_mut() };
            let entry = unsafe { nat_dir_read(handle, output) };
            if entry.is_null() {
                return Ok(Value::NIL);
            }
            // The name is borrowed until the next read. Type names are static.
            let name = unsafe { core::ffi::CStr::from_ptr(entry) };
            let name = crate::encoding::converter::external_string(name.to_bytes(), unsafe { (*dir_state(receiver)).encoding })?;
            if kind.is_null() {
                return Ok(name);
            }
            let kind = crate::value::intern_method_name(unsafe { core::ffi::CStr::from_ptr(kind) })?;
            crate::array_object::array_pair(name, kind)
        }
        Tell => {
            let handle = open_handle(env, receiver)?;
            Ok(Value::from_fixnum(unsafe { telldir(handle) } as i64))
        }
        Rewind => {
            let handle = open_handle(env, receiver)?;
            unsafe { rewinddir(handle) };
            Ok(receiver)
        }
        Seek => {
            let handle = open_handle(env, receiver)?;
            let position = coerce_value(env, first, ValueConversion::Integer)?;
            unsafe { seekdir(handle, position.as_fixnum().unwrap_or(0) as c_long) };
            Ok(position)
        }
        Close => {
            let slot = dir_handle(receiver);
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
            let handle = open_handle(env, receiver)?;
            Ok(Value::from_fixnum(unsafe { dirfd(handle) } as i64))
        }
        Path => Ok(unsafe { (*dir_state(receiver)).path }),
        Chroot => {
            let path = c_path(env, path_argument(env, first)?)?;
            zero_or_errno(env, unsafe { chroot(path.as_ptr().cast()) })
        }
        Mkdir => {
            let path = c_path(env, path_argument(env, first)?)?;
            let mode = coerce_value(env, second, ValueConversion::Integer)?;
            let mode = mode.as_fixnum().unwrap_or(0o777) as Mode;
            zero_or_errno(env, unsafe { mkdir(path.as_ptr().cast(), mode) })
        }
        Rmdir => {
            let path = c_path(env, path_argument(env, first)?)?;
            zero_or_errno(env, unsafe { rmdir(path.as_ptr().cast()) })
        }
        Pwd => {
            let mut buffer = [0u8; PATH_LIMIT];
            let Some(cwd) = crate::sys::getcwd(&mut buffer) else { return errno_error(env) };
            string_from_slice(cwd, utf8_encoding())
        }
        Chdir => {
            let path = c_path(env, path_argument(env, first)?)?;
            zero_or_errno(env, unsafe { chdir(path.as_ptr().cast()) })
        }
        Home => {
            let name_copy =
                if first.is_nil() { alloc::vec::Vec::new() } else { crate::string_object::string_to_vec(first.to_bits() as *mut c_void) };
            let Some(home) = crate::etc_module::home_directory(env, &name_copy)? else { return Ok(Value::NIL) };
            string_from_slice(&home, utf8_encoding())
        }
    }
}

// A path argument as MRI converts one: `to_path` first, then `to_str`.
pub(crate) fn path_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    let mut value = value;
    if !crate::object::is_string(value) && crate::responds_to(env, value, c"to_path")? {
        value = crate::send_with_arguments(env, value, c"to_path", &[])?;
    }
    coerce_value(env, value, ValueConversion::String)
}

rust_call!(nat_rust_dir_open, |env, receiver, args| operate(env, receiver, DirOperation::Open, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_scan, |env, receiver, args| operate(env, receiver, DirOperation::Scan, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_read, |env, receiver, args| operate(env, receiver, DirOperation::Read, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_tell, |env, receiver, args| operate(env, receiver, DirOperation::Tell, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_rewind, |env, receiver, args| operate(env, receiver, DirOperation::Rewind, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_seek, |env, receiver, args| operate(env, receiver, DirOperation::Seek, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_close, |env, receiver, args| operate(env, receiver, DirOperation::Close, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_fileno, |env, receiver, args| operate(env, receiver, DirOperation::Fileno, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_get_path, |env, receiver, args| operate(env, receiver, DirOperation::Path, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_chroot, |env, receiver, args| operate(env, receiver, DirOperation::Chroot, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_mkdir, |env, receiver, args| operate(env, receiver, DirOperation::Mkdir, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_rmdir, |env, receiver, args| operate(env, receiver, DirOperation::Rmdir, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_pwd, |env, receiver, args| operate(env, receiver, DirOperation::Pwd, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_chdir, |env, receiver, args| operate(env, receiver, DirOperation::Chdir, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_home, |env, receiver, args| operate(env, receiver, DirOperation::Home, args.get(0), args.get(1)));
rust_call!(nat_rust_dir_path_argument, |env, receiver, args| operate(env, receiver, DirOperation::PathArgument, args.get(0), args.get(1)));

// A Dir is an object header followed by this state. Rust lays the object
// out itself; there's no C++ class.
#[repr(C)]
struct DirState {
    handle: *mut c_void,
    path: Value,
    encoding: *mut c_void,
}

#[repr(C)]
struct DirObject {
    base: crate::object::RObject,
    state: DirState,
}

unsafe impl crate::object::ObjectType for DirObject {
    const TYPE: core::ffi::c_int = DIR;
}

const _: () = assert!(core::mem::offset_of!(DirObject, state) == 48);
const _: () = assert!(core::mem::size_of::<DirObject>() == 48 + core::mem::size_of::<DirState>());
const DIR: c_int = 6;

// The state of a Dir; aborts for anything else.
fn dir_state(directory: Value) -> *mut DirState {
    let Some(object) = crate::object::Gc::<DirObject>::from_value_of_types(directory, &[DIR]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).state) as *mut DirState }
}

fn dir_handle(directory: Value) -> *mut *mut c_void {
    unsafe { &raw mut (*dir_state(directory)).handle }
}

/// Dir.allocate.
///
pub(crate) fn construct_dir(klass: Value) -> RubyResult<Value> {
    crate::object::allocate_object(klass.to_bits() as *mut c_void, DIR, core::mem::size_of::<DirObject>()).map(|cell| {
        let directory = Value::from_bits(cell as u64);
        unsafe { (*dir_state(directory)).path = Value::NIL };
        directory
    })
}

/// # Safety
///
/// `object` is a live Dir cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let state = unsafe { &*dir_state(Value::from_bits(object as u64)) };
    unsafe { crate::nat_rust_visit_value(visitor, state.path) };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(state.encoding as u64)) }
}

/// # Safety
///
/// `object` is a Dir cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let state = unsafe { &mut *dir_state(Value::from_bits(object as u64)) };
    if !state.handle.is_null() {
        unsafe { closedir(state.handle) };
        state.handle = core::ptr::null_mut();
    }
}
