// Process creation for Kernel#spawn and Process.spawn.

use crate::{
    args::{nat_rust_argument_value, Args},
    array_object::ArrayHandle,
    array_packer::nat_rust_pack_argument_error,
    byte_buffer::Bytes,
    read_outcome, read_value_outcome, responds_to, send_without_arguments,
    value::{coerce_value, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

extern "C" {
    static environ: *const *const c_char;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn strlen(text: *const c_char) -> usize;
    fn posix_spawnp(
        pid: *mut c_int, file: *const c_char, actions: *const c_void, attributes: *const c_void,
        argv: *const *const c_char, envp: *const *const c_char,
    ) -> c_int;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_raise_errno_code(env: *mut c_void, code: c_int, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn argument_error(env: *mut c_void, message: &[u8], native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_pack_argument_error(env, message.as_ptr().cast(), message.len(), native_exception, &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

fn raise_errno(env: *mut c_void, code: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_raise_errno_code(env, code, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) }
}

fn contains(bytes: *const u8, length: usize, wanted: u8) -> bool {
    let mut index = 0;
    while index < length {
        if unsafe { bytes.wrapping_add(index).read() } == wanted {
            return true;
        }
        index = index.wrapping_add(1);
    }
    false
}

fn append(buffer: &mut Bytes, bytes: *const u8, length: usize) {
    let mut index = 0;
    while index < length {
        buffer.push(unsafe { bytes.wrapping_add(index).read() });
        index = index.wrapping_add(1);
    }
}

// NUL-separated strings, turned into a null-terminated pointer array once
// the buffer stops growing.
struct StringList {
    bytes: Bytes,
    count: usize,
    pointers: *mut *const c_char,
}

impl StringList {
    fn new() -> Self {
        Self { bytes: Bytes::new(), count: 0, pointers: core::ptr::null_mut() }
    }

    fn push(&mut self, bytes: *const u8, length: usize) {
        append(&mut self.bytes, bytes, length);
        self.bytes.push(0);
        self.count = self.count.wrapping_add(1);
    }

    fn pointers(&mut self) -> *const *const c_char {
        let size = self.count.wrapping_add(1).wrapping_mul(core::mem::size_of::<*const c_char>());
        self.pointers = unsafe { malloc(size) }.cast();
        if self.pointers.is_null() {
            return core::ptr::null();
        }
        let mut offset = 0;
        let mut index = 0;
        while index < self.count {
            let start = self.bytes.data.wrapping_add(offset);
            unsafe { self.pointers.wrapping_add(index).write(start.cast()) };
            offset = offset.wrapping_add(unsafe { strlen(start.cast()) }).wrapping_add(1);
            index = index.wrapping_add(1);
        }
        unsafe { self.pointers.wrapping_add(self.count).write(core::ptr::null()) };
        self.pointers
    }
}

impl Drop for StringList {
    fn drop(&mut self) {
        unsafe { free(self.pointers.cast()) };
    }
}

fn environment(env: *mut c_void, hash: Value, native_exception: *mut c_void) -> RubyResult<StringList> {
    let mut list = StringList::new();
    let mut entry = unsafe { environ };
    while !entry.is_null() && !unsafe { entry.read() }.is_null() {
        let pair = unsafe { entry.read() };
        list.push(pair.cast(), unsafe { strlen(pair) });
        entry = entry.wrapping_add(1);
    }
    let pairs = send_without_arguments(env, hash, c"to_a", native_exception)?;
    let mut index = 0;
    while let Some(pair) = ArrayHandle::from_value(pairs).and_then(|array| array.get(index)) {
        let pair = ArrayHandle::from_value(pair);
        let name = pair.as_ref().and_then(|pair| pair.get(0)).unwrap_or(Value::NIL);
        let value = pair.as_ref().and_then(|pair| pair.get(1)).unwrap_or(Value::NIL);
        let name = coerce_value(env, name, ValueConversion::String, native_exception)?;
        let (name_bytes, name_length) = string_bytes(name);
        if contains(name_bytes, name_length, b'=') {
            let mut message = Bytes::new();
            message.extend(b"environment name contains a equal : ");
            append(&mut message, name_bytes, name_length);
            let mut detail = 0;
            let status = unsafe {
                nat_rust_pack_argument_error(env, message.data.cast(), message.length, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        if contains(name_bytes, name_length, 0) {
            argument_error(env, b"string contains null byte", native_exception)?;
        }
        let value = coerce_value(env, value, ValueConversion::String, native_exception)?;
        let (value_bytes, value_length) = string_bytes(value);
        if contains(value_bytes, value_length, 0) {
            argument_error(env, b"string contains null byte", native_exception)?;
        }
        let mut combined = Bytes::new();
        append(&mut combined, name_bytes, name_length);
        combined.push(b'=');
        append(&mut combined, value_bytes, value_length);
        list.push(combined.data, combined.length);
        index = index.wrapping_add(1);
    }
    Ok(list)
}

// A command string runs through the shell when it uses quoting,
// expansion, or redirection. Otherwise it splits on whitespace.
fn command_words(bytes: *const u8, length: usize, words: &mut StringList) -> bool {
    let mut index = 0;
    while index < length {
        if matches!(unsafe { bytes.wrapping_add(index).read() }, b'"' | b'\'' | b'$' | b'<' | b'>') {
            return false;
        }
        index = index.wrapping_add(1);
    }
    index = 0;
    while index < length {
        while index < length && unsafe { bytes.wrapping_add(index).read() }.is_ascii_whitespace() {
            index = index.wrapping_add(1);
        }
        let start = index;
        while index < length && !unsafe { bytes.wrapping_add(index).read() }.is_ascii_whitespace() {
            index = index.wrapping_add(1);
        }
        if index > start {
            words.push(bytes.wrapping_add(start), index.wrapping_sub(start));
        }
    }
    true
}

unsafe fn spawn(env: *mut c_void, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let count = unsafe { Args::count(args) };
    let mut first = 0;
    let mut environment_list = None;
    if count >= 1 {
        let candidate = unsafe { nat_rust_argument_value(args, 0) };
        if responds_to(env, candidate, c"to_hash", native_exception)? {
            let hash = coerce_value(env, candidate, ValueConversion::Hash, native_exception)?;
            environment_list = Some(environment(env, hash, native_exception)?);
            first = 1;
        }
    }
    if count <= first {
        argument_error(env, b"wrong number of arguments (given 0, expected 1+)", native_exception)?;
    }

    let mut words = StringList::new();
    let mut program = StringList::new();
    if count == first.wrapping_add(1) {
        let command = coerce_value(env, unsafe { nat_rust_argument_value(args, first) }, ValueConversion::String, native_exception)?;
        let (bytes, length) = string_bytes(command);
        if command_words(bytes, length, &mut words) {
            if words.count == 0 {
                return raise_errno(env, 2, native_exception);
            }
            let first_word = words.bytes.data;
            program.push(first_word, unsafe { strlen(first_word.cast()) });
        } else {
            words.push(b"sh".as_ptr(), 2);
            words.push(b"-c".as_ptr(), 2);
            words.push(bytes, length);
            program.push(b"/bin/sh".as_ptr(), 7);
        }
    } else {
        let mut index = first;
        while index < count {
            let word = coerce_value(env, unsafe { nat_rust_argument_value(args, index) }, ValueConversion::String, native_exception)?;
            let (bytes, length) = string_bytes(word);
            words.push(bytes, length);
            if index == first {
                program.push(bytes, length);
            }
            index = index.wrapping_add(1);
        }
    }

    let argv = words.pointers();
    let envp = match environment_list.as_mut() {
        Some(list) => list.pointers(),
        None => unsafe { environ },
    };
    let mut pid: c_int = 0;
    let result = unsafe {
        posix_spawnp(&mut pid, program.bytes.data.cast(), core::ptr::null(), core::ptr::null(), argv, envp)
    };
    if result != 0 {
        return raise_errno(env, result, native_exception);
    }
    Ok(Value::from_fixnum(pid as i64))
}

/// # Safety
///
/// The environment and native argument frame are live. Both outcome slots
/// are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_process_spawn(
    env: *mut c_void, args: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(spawn(env, args, native_exception), payload) }
}
