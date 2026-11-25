// Memory primitives behind IO::Buffer. The Ruby methods, argument checks,
// and errors are in src/io/buffer.rb. The C++ IoBufferObject only stores
// the state below so the collector can trace its source.

use crate::{
    args::{nat_rust_argument_value, Args},
    read_value_outcome,
    string_object::string_from_bytes,
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_long, c_void};

const EXTERNAL: u32 = 1;
const INTERNAL: u32 = 2;
const MAPPED: u32 = 4;
const READONLY: u32 = 128;

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const MAP_PRIVATE: c_int = 2;
#[cfg(target_os = "macos")]
const MAP_ANONYMOUS: c_int = 0x1000;
#[cfg(not(target_os = "macos"))]
const MAP_ANONYMOUS: c_int = 0x20;
#[cfg(target_os = "macos")]
const PAGE_SIZE_NAME: c_int = 29;
#[cfg(not(target_os = "macos"))]
const PAGE_SIZE_NAME: c_int = 30;

// Keep this layout in sync with IoBufferState in io_buffer_object.hpp.
#[repr(C)]
pub(crate) struct BufferState {
    base: *mut u8,
    size: usize,
    flags: u32,
    source: *mut c_void,
}

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn mmap(address: *mut c_void, length: usize, prot: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
    fn munmap(address: *mut c_void, length: usize) -> c_int;
    fn memcpy(destination: *mut c_void, source: *const c_void, count: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, count: usize) -> *mut c_void;
    fn memset(destination: *mut c_void, byte: c_int, count: usize) -> *mut c_void;
    fn sysconf(name: c_int) -> c_long;
    fn read(fd: c_int, buffer: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn pread(fd: c_int, buffer: *mut c_void, count: usize, offset: i64) -> isize;
    fn pwrite(fd: c_int, buffer: *const c_void, count: usize, offset: i64) -> isize;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_io_buffer_state(buffer: Value) -> *mut BufferState;
    fn nat_rust_io_buffer_source_is_string(source: *mut c_void) -> bool;
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn page_size() -> usize {
    unsafe { sysconf(PAGE_SIZE_NAME) as usize }
}

fn allocate(size: usize, flags: u32) -> *mut u8 {
    if flags & INTERNAL != 0 {
        return unsafe { calloc(size, 1) }.cast();
    }
    if flags & MAPPED != 0 {
        let base = unsafe {
            mmap(core::ptr::null_mut(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0)
        };
        if base as isize == -1 {
            return core::ptr::null_mut();
        }
        return base.cast();
    }
    core::ptr::null_mut()
}

fn free_backing(base: *mut u8, size: usize, flags: u32) {
    if base.is_null() {
        return;
    }
    if flags & INTERNAL != 0 {
        unsafe { free(base.cast()) };
    } else if flags & MAPPED != 0 {
        unsafe { munmap(base.cast(), size) };
    }
}

fn release(state: &mut BufferState) {
    free_backing(state.base, state.size, state.flags);
    state.base = core::ptr::null_mut();
    state.size = 0;
    state.flags = 0;
    state.source = core::ptr::null_mut();
}

fn source_span(source: *mut c_void) -> Option<(*const u8, usize)> {
    if unsafe { nat_rust_io_buffer_source_is_string(source) } {
        return Some(unsafe { (nat_rust_string_bytes(source), nat_rust_string_length(source)) });
    }
    let parent = state_of(Value::from_bits(source as u64));
    if parent.base.is_null() {
        return None;
    }
    Some((parent.base, parent.size))
}

fn is_valid(state: &BufferState) -> bool {
    if state.source.is_null() {
        return true;
    }
    let Some((base, size)) = source_span(state.source) else {
        return false;
    };
    let start = base as usize;
    let ours = state.base as usize;
    ours >= start && ours.wrapping_add(state.size) <= start.wrapping_add(size)
}

fn state_of<'a>(buffer: Value) -> &'a mut BufferState {
    unsafe { &mut *nat_rust_io_buffer_state(buffer) }
}

fn number(value: Value) -> usize {
    value.as_fixnum().unwrap_or(0) as usize
}

fn store_allocation(state: &mut BufferState, size: usize, flags: u32) -> bool {
    if size == 0 {
        return true;
    }
    let base = allocate(size, flags);
    if base.is_null() {
        return false;
    }
    state.base = base;
    state.size = size;
    state.flags = flags;
    true
}

fn combine(kind: usize, left: u8, right: u8) -> u8 {
    match kind {
        0 => left & right,
        1 => left | right,
        _ => left ^ right,
    }
}

// Keep these tags in sync with src/io/buffer.rb.
#[repr(u8)]
#[allow(dead_code)] // Ruby selects the operation by number.
enum BufferOperation {
    PageSize,
    HostLittleEndian,
    Size,
    Flags,
    SetFlags,
    IsNull,
    IsValid,
    Allocate,
    Release,
    Resize,
    TransferTo,
    SliceInto,
    AttachString,
    Map,
    GetString,
    SetString,
    InvertInto,
    MaskInto,
    Copy,
    Clear,
    Transfer,
    ToBinaryString,
}

const OPERATION_COUNT: i64 = 22;

unsafe fn operate(env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let argument = |index: usize| unsafe {
        if index < Args::count(args) { nat_rust_argument_value(args, index) } else { Value::NIL }
    };
    let tag = argument(0).as_fixnum().unwrap_or(-1);
    if tag < 0 || tag >= OPERATION_COUNT {
        return Ok(Value::NIL);
    }
    let operation: BufferOperation = unsafe { core::mem::transmute(tag as u8) };
    use BufferOperation::*;
    match operation {
        PageSize => Ok(Value::from_fixnum(page_size() as i64)),
        HostLittleEndian => Ok(Value::from_bool(cfg!(target_endian = "little"))),
        Size => Ok(Value::from_fixnum(state_of(receiver).size as i64)),
        Flags => Ok(Value::from_fixnum(state_of(receiver).flags as i64)),
        SetFlags => {
            state_of(receiver).flags = number(argument(1)) as u32;
            Ok(receiver)
        }
        IsNull => Ok(Value::from_bool(state_of(receiver).base.is_null())),
        IsValid => Ok(Value::from_bool(is_valid(state_of(receiver)))),
        Allocate => {
            let state = state_of(receiver);
            release(state);
            Ok(Value::from_bool(store_allocation(state, number(argument(1)), number(argument(2)) as u32)))
        }
        Release => {
            release(state_of(receiver));
            Ok(receiver)
        }
        Resize => {
            let state = state_of(receiver);
            let (size, flags) = (number(argument(1)), number(argument(2)) as u32);
            let base = allocate(size, flags);
            if base.is_null() {
                return Ok(Value::from_bool(false));
            }
            let copied = state.size.min(size);
            if copied > 0 {
                unsafe { memcpy(base.cast(), state.base.cast(), copied) };
            }
            free_backing(state.base, state.size, state.flags);
            state.base = base;
            state.size = size;
            state.flags = flags;
            Ok(Value::from_bool(true))
        }
        TransferTo => {
            let (source, target) = (state_of(receiver), state_of(argument(1)));
            target.base = source.base;
            target.size = source.size;
            target.flags = source.flags;
            target.source = source.source;
            source.base = core::ptr::null_mut();
            source.size = 0;
            source.flags = 0;
            source.source = core::ptr::null_mut();
            Ok(argument(1))
        }
        SliceInto => {
            let (source, target) = (state_of(receiver), state_of(argument(1)));
            let offset = number(argument(2));
            target.base = if source.base.is_null() { source.base } else { source.base.wrapping_add(offset) };
            target.size = number(argument(3));
            target.flags = source.flags & READONLY;
            target.source = if source.source.is_null() { receiver.to_bits() as *mut c_void } else { source.source };
            Ok(argument(1))
        }
        AttachString => {
            let state = state_of(receiver);
            let string = argument(1).to_bits() as *mut c_void;
            state.base = unsafe { nat_rust_string_bytes(string) } as *mut u8;
            state.size = unsafe { nat_rust_string_length(string) };
            state.flags = number(argument(2)) as u32;
            state.source = string;
            Ok(receiver)
        }
        Map => {
            let fd = number(argument(1)) as c_int;
            let (size, offset, flags) = (number(argument(2)), number(argument(3)), number(argument(4)) as u32);
            let prot = if flags & READONLY != 0 { PROT_READ } else { PROT_READ | PROT_WRITE };
            let sharing = if flags & EXTERNAL != 0 { MAP_SHARED } else { MAP_PRIVATE };
            let base = unsafe { mmap(core::ptr::null_mut(), size, prot, sharing, fd, offset as i64) };
            if base as isize == -1 {
                let mut detail = 0;
                let status = unsafe { nat_rust_env_errno(env, native_exception, &mut detail) };
                return read_value_outcome(status, detail);
            }
            let state = state_of(receiver);
            state.base = base.cast();
            state.size = size;
            state.flags = flags;
            Ok(receiver)
        }
        GetString => {
            let state = state_of(receiver);
            let (offset, length) = (number(argument(1)), number(argument(2)));
            let encoding = argument(3).to_bits() as *mut c_void;
            if state.base.is_null() {
                return string_from_bytes(core::ptr::null(), 0, encoding, native_exception);
            }
            string_from_bytes(state.base.wrapping_add(offset), length, encoding, native_exception)
        }
        SetString => {
            let state = state_of(receiver);
            let source = argument(1).to_bits() as *mut c_void;
            let (offset, length, source_offset) = (number(argument(2)), number(argument(3)), number(argument(4)));
            if length > 0 {
                let bytes = unsafe { nat_rust_string_bytes(source) }.wrapping_add(source_offset);
                unsafe { memcpy(state.base.wrapping_add(offset).cast(), bytes.cast(), length) };
            }
            Ok(Value::from_fixnum(length as i64))
        }
        InvertInto => {
            let source = state_of(receiver);
            let (base, size) = (source.base, source.size);
            let target = state_of(argument(1));
            let mut index = 0;
            while index < size {
                let byte = unsafe { base.wrapping_add(index).read() };
                unsafe { target.base.wrapping_add(index).write(!byte) };
                index = index.wrapping_add(1);
            }
            Ok(argument(1))
        }
        MaskInto => {
            let kind = number(argument(1));
            let source = state_of(receiver);
            let (base, size) = (source.base, source.size);
            let mask = state_of(argument(2));
            let (mask_base, mask_size) = (mask.base, mask.size);
            let target = state_of(argument(3));
            let mut index = 0;
            while index < size {
                let byte = unsafe { base.wrapping_add(index).read() };
                let bits = unsafe { mask_base.wrapping_add(index.checked_rem(mask_size).unwrap_or(0)).read() };
                unsafe { target.base.wrapping_add(index).write(combine(kind, byte, bits)) };
                index = index.wrapping_add(1);
            }
            Ok(argument(3))
        }
        Copy => {
            let target = state_of(receiver);
            let source = state_of(argument(1));
            let (offset, length, source_offset) = (number(argument(2)), number(argument(3)), number(argument(4)));
            if length > 0 {
                unsafe {
                    memmove(target.base.wrapping_add(offset).cast(), source.base.wrapping_add(source_offset).cast(), length)
                };
            }
            Ok(Value::from_fixnum(length as i64))
        }
        Clear => {
            let state = state_of(receiver);
            let (fill, offset, length) = (number(argument(1)) as u8, number(argument(2)), number(argument(3)));
            if length > 0 {
                unsafe { memset(state.base.wrapping_add(offset).cast(), fill as c_int, length) };
            }
            Ok(receiver)
        }
        Transfer => {
            let state = state_of(receiver);
            let kind = number(argument(1));
            let fd = number(argument(2)) as c_int;
            let (offset, length) = (number(argument(3)), number(argument(4)));
            let from = argument(5).as_fixnum().unwrap_or(0);
            let base = state.base.wrapping_add(offset);
            let result = unsafe {
                match kind {
                    0 => read(fd, base.cast(), length),
                    1 => write(fd, base.cast(), length),
                    2 => pread(fd, base.cast(), length, from),
                    _ => pwrite(fd, base.cast(), length, from),
                }
            };
            if result < 0 {
                return Ok(Value::from_fixnum((unsafe { errno_location().read() } as i64).wrapping_neg()));
            }
            Ok(Value::from_fixnum(result as i64))
        }
        ToBinaryString => {
            let state = state_of(receiver);
            let size = if state.base.is_null() { 0 } else { state.size };
            string_from_bytes(state.base, size, argument(1).to_bits() as *mut c_void, native_exception)
        }
    }
}

/// # Safety
///
/// The environment, receiver, and native argument frame are live. Both
/// outcome slots are writable. Instance operations require an IO::Buffer
/// receiver, and buffer arguments must be IO::Buffer instances.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_buffer_operation(
    env: *mut c_void, receiver: Value, args: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(operate(env, receiver, args, native_exception), payload) }
}

/// # Safety
///
/// The state belongs to a live IO::Buffer being destroyed.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_buffer_release(state: *mut BufferState) {
    release(unsafe { &mut *state });
}
