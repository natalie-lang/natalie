#![no_std]

// Loads a shared library built with `--compilation-type=shared-object` and
// runs its initializer.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    integer_error, raise_message, read_value_outcome, string_bytes, string_from_c_str, top_level_constant, Status, Value,
};

extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn nat_llvm_call_library_initializer(
        initializer: *mut c_void, env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

const RTLD_NOW: c_int = 2;
#[cfg(target_os = "macos")]
const RTLD_GLOBAL: c_int = 8;
#[cfg(not(target_os = "macos"))]
const RTLD_GLOBAL: c_int = 0x100;

// A NUL-terminated copy of a short String.
fn c_string(string: Value) -> Option<[u8; 1024]> {
    let (bytes, length) = string_bytes(string);
    let mut buffer = [0u8; 1024];
    if length >= buffer.len() {
        return None;
    }
    let mut index = 0;
    while index < length {
        if let Some(slot) = buffer.get_mut(index) {
            *slot = unsafe { bytes.wrapping_add(index).read() };
        }
        index = index.wrapping_add(1);
    }
    Some(buffer)
}

fn raise_dl_error<T>(env: *mut c_void, ne: *mut c_void) -> natalie_runtime::ext::RubyResult<T> {
    let message = string_from_c_str(unsafe { dlerror() }, ne)?;
    let class = top_level_constant(env, c"RuntimeError", ne)?;
    raise_message(env, class, message, ne)
}

// [path, initializer symbol, self] => what the initializer returns. The
// library stays loaded for the rest of the process, since methods and
// literals it defined can point into it.
natalie_runtime::rust_call!(nat_test_load_library, |env, _, args, ne| {
    let (Some(path), Some(symbol)) = (c_string(args.get(0)), c_string(args.get(1))) else {
        return integer_error(env, c"ArgumentError", c"path or symbol too long", ne);
    };
    let handle = unsafe { dlopen(path.as_ptr().cast(), RTLD_NOW | RTLD_GLOBAL) };
    if handle.is_null() {
        return raise_dl_error(env, ne);
    }
    let initializer = unsafe { dlsym(handle, symbol.as_ptr().cast()) };
    if initializer.is_null() {
        return raise_dl_error(env, ne);
    }
    let mut payload = 0;
    let status = unsafe { nat_llvm_call_library_initializer(initializer, env, args.get(2), ne, &mut payload) };
    read_value_outcome(status, payload)
});
