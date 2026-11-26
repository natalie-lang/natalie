// IO::Buffer, with its methods bound directly to Rust. src/io/buffer.rb
// defines only the constants and error classes. The C++ IoBufferObject
// stores the state below so the collector can trace its source.

use crate::{
    integer_methods::integer_error,
    read_value_outcome,
    rust_call::rust_call,
    rust_method::{rust_method, Keywords, MethodArgs},
    string_object::{nat_rust_binary_encoding, string_from_bytes},
    value::{coerce_value, intern_method_name, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_int, c_long, c_void, CStr};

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
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn abort() -> !;
}

fn string_span(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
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
    if unsafe { crate::object::is_string(Value::from_bits(source as u64)) } {
        return Some(unsafe { (crate::string_object::string_bytes_address(source), crate::string_object::string_length_at(source)) });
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
    unsafe { &mut *io_buffer_state(buffer) }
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

const SHARED: u32 = 8;
const LOCKED: u32 = 32;
const PRIVATE: u32 = 64;
const FLAGS_MASK: u32 = EXTERNAL | INTERNAL | MAPPED | SHARED | LOCKED | PRIVATE | READONLY;

fn send(env: *mut c_void, receiver: Value, method: &CStr, arguments: &[Value], ne: *mut c_void) -> RubyResult<Value> {
    crate::send_with_arguments(env, receiver, method, arguments, ne)
}

fn text(prefix: &CStr, ne: *mut c_void) -> RubyResult<Value> {
    crate::format_start(prefix, ne)
}

fn buffer_class(env: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let io = crate::top_level_constant(env, c"IO", ne)?;
    let name = intern_method_name(c"Buffer", ne)?;
    send(env, io, c"const_get", &[name], ne)
}

fn raise_with(env: *mut c_void, class: Value, message: Value, ne: *mut c_void) -> RubyResult<Value> {
    let exception = send(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
}

// Raises IO::Buffer::<name>, such as AccessError or LockedError.
fn buffer_error<T>(env: *mut c_void, name: &CStr, message: &CStr, ne: *mut c_void) -> RubyResult<T> {
    let buffer = buffer_class(env, ne)?;
    let name = intern_method_name(name, ne)?;
    let class = send(env, buffer, c"const_get", &[name], ne)?;
    raise_with(env, class, text(message, ne)?, ne)?;
    unreachable_value()
}

fn top_level_error<T>(env: *mut c_void, name: &CStr, message: Value, ne: *mut c_void) -> RubyResult<T> {
    let class = crate::top_level_constant(env, name, ne)?;
    raise_with(env, class, message, ne)?;
    unreachable_value()
}

fn unreachable_value<T>() -> RubyResult<T> {
    unsafe { abort() }
}

// "wrong argument type X (expected Y)".
fn wrong_type<T>(env: *mut c_void, value: Value, expected: &CStr, ne: *mut c_void) -> RubyResult<T> {
    let message = text(c"wrong argument type ", ne)?;
    let name = if value.is_nil() { text(c"nil", ne)? } else { send(env, send(env, value, c"class", &[], ne)?, c"to_s", &[], ne)? };
    send(env, message, c"<<", &[name], ne)?;
    send(env, message, c"<<", &[text(c" (expected ", ne)?], ne)?;
    send(env, message, c"<<", &[text(expected, ne)?], ne)?;
    send(env, message, c"<<", &[text(c")", ne)?], ne)?;
    top_level_error(env, c"TypeError", message, ne)
}

// MRI's checks for sizes, offsets, and lengths: an Integer (no conversion)
// that isn't negative and fits a long.
fn non_negative(env: *mut c_void, value: Value, message: &CStr, ne: *mut c_void) -> RubyResult<usize> {
    if !unsafe { crate::object::is_integer(value) } {
        return integer_error(env, c"TypeError", c"not an Integer", ne);
    }
    match value.as_fixnum() {
        Some(number) if number < 0 => {
            let message = text(message, ne)?;
            top_level_error(env, c"ArgumentError", message, ne)
        }
        Some(number) => Ok(number as usize),
        None if send(env, value, c"negative?", &[], ne)?.is_truthy() => {
            let message = text(message, ne)?;
            top_level_error(env, c"ArgumentError", message, ne)
        }
        None => integer_error(env, c"RangeError", c"bignum too big to convert into `long'", ne),
    }
}

fn size_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<usize> {
    non_negative(env, value, c"Size can't be negative!", ne)
}

fn offset_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<usize> {
    non_negative(env, value, c"Offset can't be negative!", ne)
}

fn length_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<usize> {
    non_negative(env, value, c"Length can't be negative!", ne)
}

fn flags_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<u32> {
    Ok(non_negative(env, value, c"Flags can't be negative!", ne)? as u32 & FLAGS_MASK)
}

fn default_flags(size: usize) -> u32 {
    if size >= page_size() { MAPPED } else { INTERNAL }
}

fn new_buffer(env: *mut c_void, receiver: Value, ne: *mut c_void) -> RubyResult<Value> {
    let class = send(env, receiver, c"class", &[], ne)?;
    send(env, class, c"allocate", &[], ne)
}

fn allocate_into(env: *mut c_void, buffer: Value, size: usize, flags: u32, ne: *mut c_void) -> RubyResult<()> {
    let state = state_of(buffer);
    release(state);
    if !store_allocation(state, size, flags) {
        return buffer_error(env, c"AllocationError", c"Could not allocate buffer!", ne);
    }
    Ok(())
}

fn assert_valid(env: *mut c_void, buffer: Value, ne: *mut c_void) -> RubyResult<()> {
    if !is_valid(state_of(buffer)) {
        return buffer_error(env, c"InvalidatedError", c"Buffer has been invalidated!", ne);
    }
    Ok(())
}

fn assert_writable(env: *mut c_void, buffer: Value, ne: *mut c_void) -> RubyResult<()> {
    if state_of(buffer).flags & READONLY != 0 {
        return buffer_error(env, c"AccessError", c"Buffer is not writable!", ne);
    }
    Ok(())
}

// (offset = 0, length = size - offset) from the arguments starting at `first`.
fn span(env: *mut c_void, buffer: Value, args: MethodArgs, first: usize, ne: *mut c_void) -> RubyResult<(usize, usize)> {
    let offset = if args.len() > first { offset_argument(env, args.get(first), ne)? } else { 0 };
    let size = state_of(buffer).size;
    let length = if args.len() > first.wrapping_add(1) {
        length_argument(env, args.get(first.wrapping_add(1)), ne)?
    } else {
        size.saturating_sub(offset)
    };
    Ok((offset, length))
}

fn buffer_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    let class = buffer_class(env, ne)?;
    if send(env, value, c"is_a?", &[class], ne)?.is_truthy() {
        return Ok(value);
    }
    wrong_type(env, value, c"IO::Buffer", ne)
}

fn file_descriptor(env: *mut c_void, io: Value, ne: *mut c_void) -> RubyResult<c_int> {
    let class = crate::top_level_constant(env, c"IO", ne)?;
    let file = send(env, class, c"try_convert", &[io], ne)?;
    if file.is_nil() {
        return wrong_type(env, io, c"IO", ne);
    }
    Ok(send(env, file, c"fileno", &[], ne)?.as_fixnum().unwrap_or(-1) as c_int)
}

fn string_argument(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::is_string(value) } {
        return Ok(value);
    }
    crate::value::conversion_error(env, value, c"String", crate::value::ConversionError::Implicit, ne)
}

fn binary_string(bytes: *const u8, length: usize, ne: *mut c_void) -> RubyResult<Value> {
    string_from_bytes(bytes, length, unsafe { nat_rust_binary_encoding() }, ne)
}

const TYPES: [(&CStr, &CStr, usize); 18] = [
    (c"U8", c"C", 1),
    (c"S8", c"c", 1),
    (c"u16", c"S<", 2),
    (c"U16", c"S>", 2),
    (c"s16", c"s<", 2),
    (c"S16", c"s>", 2),
    (c"u32", c"L<", 4),
    (c"U32", c"L>", 4),
    (c"s32", c"l<", 4),
    (c"S32", c"l>", 4),
    (c"u64", c"Q<", 8),
    (c"U64", c"Q>", 8),
    (c"s64", c"q<", 8),
    (c"S64", c"q>", 8),
    (c"f32", c"e", 4),
    (c"F32", c"g", 4),
    (c"f64", c"E", 8),
    (c"F64", c"G", 8),
];

// The pack directive and width for a type name like :U8 or :f64.
fn data_type(env: *mut c_void, name: Value, ne: *mut c_void) -> RubyResult<(&'static CStr, usize)> {
    let symbol = if unsafe { crate::object::is_string(name) } {
        send(env, name, c"to_sym", &[], ne)?
    } else if unsafe { crate::object::is_symbol(name) } {
        name
    } else {
        let message = send(env, name, c"inspect", &[], ne)?;
        send(env, message, c"<<", &[text(c" is not a symbol nor a string", ne)?], ne)?;
        return top_level_error(env, c"TypeError", message, ne);
    };
    let mut index: usize = 0;
    while let Some(&(type_name, directive, width)) = TYPES.get(index) {
        if intern_method_name(type_name, ne)?.to_bits() == symbol.to_bits() {
            return Ok((directive, width));
        }
        index = index.wrapping_add(1);
    }
    integer_error(env, c"ArgumentError", c"Invalid type name!", ne)
}

fn type_extends_beyond(env: *mut c_void, offset: usize, size: usize, ne: *mut c_void) -> RubyResult<Value> {
    let message = text(c"Type extends beyond end of buffer! (offset=", ne)?;
    send(env, message, c"<<", &[send(env, Value::from_fixnum(offset as i64), c"to_s", &[], ne)?], ne)?;
    send(env, message, c"<<", &[text(c" > size=", ne)?], ne)?;
    send(env, message, c"<<", &[send(env, Value::from_fixnum(size as i64), c"to_s", &[], ne)?], ne)?;
    send(env, message, c"<<", &[text(c")", ne)?], ne)?;
    top_level_error(env, c"ArgumentError", message, ne)
}

fn get_string(buffer: Value, offset: usize, length: usize, encoding: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    let state = state_of(buffer);
    if state.base.is_null() || length == 0 {
        return string_from_bytes(core::ptr::null(), 0, encoding, ne);
    }
    string_from_bytes(state.base.wrapping_add(offset), length, encoding, ne)
}

fn set_bytes(buffer: Value, offset: usize, bytes: *const u8, length: usize) {
    if length > 0 {
        unsafe { memcpy(state_of(buffer).base.wrapping_add(offset).cast(), bytes.cast(), length) };
    }
}

type Ne = *mut c_void;

unsafe fn buffer_for(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let string = string_argument(env, args.get(0), ne)?;
    let buffer = send(env, receiver, c"allocate", &[], ne)?;
    if block.is_null() {
        let copy = send(env, send(env, string, c"dup", &[], ne)?, c"freeze", &[], ne)?;
        attach_string(buffer, copy, EXTERNAL | READONLY);
        return Ok(buffer);
    }
    let frozen = send(env, string, c"frozen?", &[], ne)?.is_truthy();
    attach_string(buffer, string, if frozen { EXTERNAL | READONLY } else { EXTERNAL });
    let result = unsafe { crate::Block::new(env, block, ne) }.run(&[buffer]);
    release(state_of(buffer));
    result
}

unsafe fn buffer_string(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"LocalJumpError", c"no block given", ne);
    }
    let size = non_negative(env, args.get(0), c"negative string size (or size too big)", ne)?;
    let mut zeros = crate::byte_buffer::Bytes::new();
    let mut index: usize = 0;
    while index < size {
        zeros.push(0);
        index = index.wrapping_add(1);
    }
    let string = binary_string(zeros.data, zeros.length, ne)?;
    let buffer = send(env, receiver, c"allocate", &[], ne)?;
    attach_string(buffer, string, EXTERNAL);
    let result = unsafe { crate::Block::new(env, block, ne) }.run(&[buffer]);
    release(state_of(buffer));
    result.map(|_| string)
}

fn attach_string(buffer: Value, string: Value, flags: u32) {
    let state = state_of(buffer);
    let pointer = string.to_bits() as *mut c_void;
    state.base = unsafe { crate::string_object::string_bytes_address(pointer) } as *mut u8;
    state.size = unsafe { crate::string_object::string_length_at(pointer) };
    state.flags = flags;
    state.source = pointer;
}

unsafe fn buffer_map(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let io = args.get(0);
    let fd = file_descriptor(env, io, ne)?;
    let class = crate::top_level_constant(env, c"IO", ne)?;
    let file = send(env, class, c"try_convert", &[io], ne)?;
    let file_size = send(env, send(env, file, c"stat", &[], ne)?, c"size", &[], ne)?.as_fixnum().unwrap_or(0);
    if file_size <= 0 {
        return integer_error(env, c"ArgumentError", c"Invalid negative or zero file size!", ne);
    }
    let size_given = !args.get(1).is_nil();
    let mut size = file_size as usize;
    if size_given {
        size = size_argument(env, args.get(1), ne)?;
        if size == 0 {
            return integer_error(env, c"ArgumentError", c"Size can't be zero!", ne);
        }
        if size > file_size as usize {
            return integer_error(env, c"ArgumentError", c"Size can't be larger than file size!", ne);
        }
    }
    let mut offset: i64 = 0;
    if args.len() > 2 {
        let value = coerce_value(env, args.get(2), ValueConversion::Integer, ne)?;
        offset = value.as_fixnum().unwrap_or(i64::MAX);
        if offset < 0 {
            return integer_error(env, c"ArgumentError", c"Offset can't be negative!", ne);
        }
        if offset >= file_size {
            return integer_error(env, c"ArgumentError", c"Offset too large!", ne);
        }
        let remaining = file_size.wrapping_sub(offset) as usize;
        if !size_given {
            size = remaining;
        } else if remaining < size {
            return integer_error(env, c"ArgumentError", c"Offset too large!", ne);
        }
    }
    let requested = if args.len() > 3 { flags_argument(env, args.get(3), ne)? } else { 0 };
    let mut flags = MAPPED | (requested & READONLY);
    flags |= if requested & PRIVATE != 0 { PRIVATE } else { EXTERNAL | SHARED };
    let prot = if flags & READONLY != 0 { PROT_READ } else { PROT_READ | PROT_WRITE };
    let sharing = if flags & EXTERNAL != 0 { MAP_SHARED } else { MAP_PRIVATE };
    let base = unsafe { mmap(core::ptr::null_mut(), size, prot, sharing, fd, offset) };
    if base as isize == -1 {
        let mut detail = 0;
        let status = unsafe { nat_rust_env_errno(env, ne, &mut detail) };
        return read_value_outcome(status, detail);
    }
    let buffer = send(env, receiver, c"allocate", &[], ne)?;
    let state = state_of(buffer);
    state.base = base.cast();
    state.size = size;
    state.flags = flags;
    Ok(buffer)
}

unsafe fn buffer_initialize(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let size = if args.len() > 0 {
        size_argument(env, args.get(0), ne)?
    } else {
        let class = send(env, receiver, c"class", &[], ne)?;
        let name = intern_method_name(c"DEFAULT_SIZE", ne)?;
        send(env, class, c"const_get", &[name], ne)?.as_fixnum().unwrap_or(0) as usize
    };
    let flags = if args.len() > 1 { flags_argument(env, args.get(1), ne)? } else { default_flags(size) };
    allocate_into(env, receiver, size, flags, ne)?;
    Ok(Value::NIL)
}

fn flag(receiver: Value, bit: u32) -> RubyResult<Value> {
    Ok(Value::from_bool(state_of(receiver).flags & bit != 0))
}

unsafe fn buffer_free(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Buffer is locked!", ne);
    }
    release(state_of(receiver));
    Ok(receiver)
}

unsafe fn buffer_resize(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Cannot resize locked buffer!", ne);
    }
    let new_size = size_argument(env, args.get(0), ne)?;
    let state = state_of(receiver);
    if state.base.is_null() {
        if new_size != 0 {
            allocate_into(env, receiver, new_size, default_flags(new_size), ne)?;
        }
        return Ok(receiver);
    }
    if state.flags & EXTERNAL != 0 {
        return buffer_error(env, c"AccessError", c"Cannot resize external buffer!", ne);
    }
    if new_size == 0 {
        release(state);
        return Ok(receiver);
    }
    let flags = if state.flags & INTERNAL != 0 {
        INTERNAL
    } else if state.flags & MAPPED != 0 && cfg!(target_os = "linux") {
        MAPPED
    } else {
        default_flags(new_size)
    };
    let base = allocate(new_size, flags);
    if base.is_null() {
        return buffer_error(env, c"AllocationError", c"Could not allocate buffer!", ne);
    }
    let copied = state.size.min(new_size);
    if copied > 0 {
        unsafe { memcpy(base.cast(), state.base.cast(), copied) };
    }
    free_backing(state.base, state.size, state.flags);
    state.base = base;
    state.size = new_size;
    state.flags = flags;
    Ok(receiver)
}

unsafe fn buffer_transfer(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Cannot transfer ownership of locked buffer!", ne);
    }
    let target = new_buffer(env, receiver, ne)?;
    let (source, destination) = (state_of(receiver), state_of(target));
    destination.base = source.base;
    destination.size = source.size;
    destination.flags = source.flags;
    destination.source = source.source;
    source.base = core::ptr::null_mut();
    source.size = 0;
    source.flags = 0;
    source.source = core::ptr::null_mut();
    Ok(target)
}

unsafe fn buffer_locked(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"LocalJumpError", c"no block given", ne);
    }
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Buffer already locked!", ne);
    }
    state_of(receiver).flags |= LOCKED;
    let result = unsafe { crate::Block::new(env, block, ne) }.run(&[receiver]);
    state_of(receiver).flags &= !LOCKED;
    result
}

unsafe fn buffer_slice(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let (offset, length) = span(env, receiver, args, 0, ne)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return integer_error(env, c"ArgumentError", c"Specified offset+length exceeds source size!", ne);
    }
    let target = new_buffer(env, receiver, ne)?;
    let (source, slice) = (state_of(receiver), state_of(target));
    slice.base = if source.base.is_null() { source.base } else { source.base.wrapping_add(offset) };
    slice.size = length;
    slice.flags = source.flags & READONLY;
    slice.source = if source.source.is_null() { receiver.to_bits() as *mut c_void } else { source.source };
    Ok(target)
}

unsafe fn buffer_to_s(_: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    get_string(receiver, 0, if state.base.is_null() { 0 } else { state.size }, unsafe { nat_rust_binary_encoding() }, ne)
}

unsafe fn buffer_get_string(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    assert_valid(env, receiver, ne)?;
    let (offset, length) = span(env, receiver, args, 0, ne)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds source size!", ne);
    }
    let encoding = if args.get(2).is_nil() {
        unsafe { nat_rust_binary_encoding() }
    } else {
        let class = crate::top_level_constant(env, c"Encoding", ne)?;
        send(env, class, c"find", &[args.get(2)], ne)?.to_bits() as *mut c_void
    };
    get_string(receiver, offset, length, encoding, ne)
}

unsafe fn buffer_set_string(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    assert_writable(env, receiver, ne)?;
    assert_valid(env, receiver, ne)?;
    let source = string_argument(env, args.get(0), ne)?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1), ne)? } else { 0 };
    let source_offset = if args.len() > 3 { offset_argument(env, args.get(3), ne)? } else { 0 };
    let (bytes, source_length) = string_span(source);
    let available = source_length.saturating_sub(source_offset);
    let length = if args.len() > 2 { length_argument(env, args.get(2), ne)?.min(available) } else { available };
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds target size!", ne);
    }
    set_bytes(receiver, offset, bytes.wrapping_add(source_offset), length);
    Ok(Value::from_fixnum(length as i64))
}

fn get_value(env: *mut c_void, receiver: Value, name: Value, offset: Value, ne: Ne) -> RubyResult<Value> {
    assert_valid(env, receiver, ne)?;
    let (directive, width) = data_type(env, name, ne)?;
    let offset = offset_argument(env, offset, ne)?;
    let size = state_of(receiver).size;
    if offset.wrapping_add(width) > size {
        return type_extends_beyond(env, offset, size, ne);
    }
    let bytes = get_string(receiver, offset, width, unsafe { nat_rust_binary_encoding() }, ne)?;
    send(env, bytes, c"unpack1", &[text(directive, ne)?], ne)
}

unsafe fn buffer_get_value(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    get_value(env, receiver, args.get(0), args.get(1), ne)
}

unsafe fn buffer_set_value(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    assert_writable(env, receiver, ne)?;
    assert_valid(env, receiver, ne)?;
    let (directive, width) = data_type(env, args.get(0), ne)?;
    let offset = offset_argument(env, args.get(1), ne)?;
    let size = state_of(receiver).size;
    if offset.wrapping_add(width) > size {
        return type_extends_beyond(env, offset, size, ne);
    }
    let (_, values) = crate::array_object::ArrayHandle::create(1, ne)?;
    send(env, values, c"<<", &[args.get(2)], ne)?;
    let packed = send(env, values, c"pack", &[text(directive, ne)?], ne)?;
    let (bytes, length) = string_span(packed);
    set_bytes(receiver, offset, bytes, length.min(width));
    Ok(Value::from_fixnum(offset.wrapping_add(width) as i64))
}

unsafe fn buffer_copy(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    assert_writable(env, receiver, ne)?;
    assert_valid(env, receiver, ne)?;
    let source = buffer_argument(env, args.get(0), ne)?;
    assert_valid(env, source, ne)?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1), ne)? } else { 0 };
    let source_offset = if args.len() > 3 { offset_argument(env, args.get(3), ne)? } else { 0 };
    let source_size = state_of(source).size;
    if source_offset > source_size {
        return integer_error(env, c"ArgumentError", c"The given source offset is bigger than the source itself!", ne);
    }
    let length = if args.get(2).is_nil() { source_size.wrapping_sub(source_offset) } else { length_argument(env, args.get(2), ne)? };
    if source_offset.wrapping_add(length) > source_size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds source size!", ne);
    }
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds target size!", ne);
    }
    if length > 0 {
        let from = state_of(source).base.wrapping_add(source_offset);
        unsafe { memmove(state_of(receiver).base.wrapping_add(offset).cast(), from.cast(), length) };
    }
    Ok(Value::from_fixnum(length as i64))
}

unsafe fn buffer_clear(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    assert_writable(env, receiver, ne)?;
    assert_valid(env, receiver, ne)?;
    let fill = if args.len() > 0 { non_negative(env, args.get(0), c"Value can't be negative!", ne)? & 0xff } else { 0 };
    let (offset, length) = span(env, receiver, args, 1, ne)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds buffer size!", ne);
    }
    if length > 0 {
        unsafe { memset(state_of(receiver).base.wrapping_add(offset).cast(), fill as c_int, length) };
    }
    Ok(receiver)
}

// read, write, pread, and pwrite: (io, [from,] length = size - offset, offset = 0).
// Returns the byte count, or the negated errno.
fn transfer_io(env: *mut c_void, receiver: Value, args: MethodArgs, kind: u8, ne: Ne) -> RubyResult<Value> {
    let positioned = kind >= 2;
    if kind == 0 || kind == 2 {
        assert_writable(env, receiver, ne)?;
    }
    assert_valid(env, receiver, ne)?;
    let first: usize = if positioned { 2 } else { 1 };
    let offset = if args.len() > first.wrapping_add(1) { offset_argument(env, args.get(first.wrapping_add(1)), ne)? } else { 0 };
    let size = state_of(receiver).size;
    let length = if args.len() > first { length_argument(env, args.get(first), ne)? } else { size.saturating_sub(offset) };
    if offset.wrapping_add(length) > size {
        return integer_error(env, c"ArgumentError", c"Specified offset+length exceeds buffer size!", ne);
    }
    let fd = file_descriptor(env, args.get(0), ne)?;
    let from = if positioned {
        coerce_value(env, args.get(1), ValueConversion::Integer, ne)?.as_fixnum().unwrap_or(0)
    } else {
        0
    };
    let base = state_of(receiver).base.wrapping_add(offset);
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

unsafe fn buffer_each(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let name = if args.len() > 0 { args.get(0) } else { intern_method_name(c"U8", ne)? };
    let name = if unsafe { crate::object::is_string(name) } { send(env, name, c"to_sym", &[], ne)? } else { name };
    if block.is_null() {
        let mut arguments = [intern_method_name(c"each", ne)?, name, Value::NIL, Value::NIL];
        let count = args.len().max(1).wrapping_add(1).min(arguments.len());
        let mut index: usize = 1;
        while index < args.len() && index < 3 {
            if let Some(slot) = arguments.get_mut(index.wrapping_add(1)) {
                *slot = args.get(index);
            }
            index = index.wrapping_add(1);
        }
        let used = arguments.get(..count).unwrap_or(&arguments);
        return send(env, receiver, c"enum_for", used, ne);
    }
    assert_valid(env, receiver, ne)?;
    let (_, width) = data_type(env, name, ne)?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1), ne)? } else { 0 };
    let count = if args.len() > 2 {
        length_argument(env, args.get(2), ne)?
    } else {
        state_of(receiver).size.saturating_sub(offset).checked_div(width).unwrap_or(0)
    };
    let mut runner = unsafe { crate::Block::new(env, block, ne) };
    let mut index: usize = 0;
    while index < count {
        let current = offset.wrapping_add(index.wrapping_mul(width));
        let value = get_value(env, receiver, name, Value::from_fixnum(current as i64), ne)?;
        runner.run(&[Value::from_fixnum(current as i64), value])?;
        index = index.wrapping_add(1);
    }
    Ok(receiver)
}

// ~, &, |, and ^ return a new buffer; not!, and!, or!, and xor! work in place.
fn combine_into(env: *mut c_void, receiver: Value, mask: Option<Value>, kind: usize, in_place: bool, ne: Ne) -> RubyResult<Value> {
    if in_place {
        assert_writable(env, receiver, ne)?;
    }
    assert_valid(env, receiver, ne)?;
    let mask = match mask {
        Some(mask) => {
            let mask = buffer_argument(env, mask, ne)?;
            assert_valid(env, mask, ne)?;
            if state_of(mask).size == 0 {
                return buffer_error(env, c"MaskError", c"Zero-length mask given!", ne);
            }
            Some(mask)
        }
        None => None,
    };
    let size = state_of(receiver).size;
    let target = if in_place {
        receiver
    } else {
        let target = new_buffer(env, receiver, ne)?;
        if size == 0 {
            return Ok(target);
        }
        allocate_into(env, target, size, default_flags(size), ne)?;
        target
    };
    let base = state_of(receiver).base;
    let destination = state_of(target).base;
    let mut index: usize = 0;
    while index < size {
        let byte = unsafe { base.wrapping_add(index).read() };
        let result = match mask {
            Some(mask) => {
                let mask = state_of(mask);
                let bits = unsafe { mask.base.wrapping_add(index.checked_rem(mask.size).unwrap_or(0)).read() };
                combine(kind, byte, bits)
            }
            None => !byte,
        };
        unsafe { destination.wrapping_add(index).write(result) };
        index = index.wrapping_add(1);
    }
    Ok(target)
}

rust_call!(nat_rust_io_buffer_page_size, |_, _, _, _| Ok(Value::from_fixnum(page_size() as i64)));
rust_call!(nat_rust_io_buffer_host_little_endian, |_, _, _, _| Ok(Value::from_bool(cfg!(target_endian = "little"))));

rust_method!(nat_rust_io_buffer_for, buffer_for);
rust_method!(nat_rust_io_buffer_string, buffer_string);
rust_method!(nat_rust_io_buffer_map, buffer_map);
rust_method!(nat_rust_io_buffer_initialize, buffer_initialize);
rust_method!(nat_rust_io_buffer_size, |_, receiver, _, _, _, _| Ok(Value::from_fixnum(state_of(receiver).size as i64)));
rust_method!(nat_rust_io_buffer_null, |_, receiver, _, _, _, _| Ok(Value::from_bool(state_of(receiver).base.is_null())));
rust_method!(nat_rust_io_buffer_empty, |_, receiver, _, _, _, _| Ok(Value::from_bool(state_of(receiver).size == 0)));
rust_method!(nat_rust_io_buffer_valid, |_, receiver, _, _, _, _| Ok(Value::from_bool(is_valid(state_of(receiver)))));
rust_method!(nat_rust_io_buffer_external, |_, receiver, _, _, _, _| flag(receiver, EXTERNAL));
rust_method!(nat_rust_io_buffer_internal, |_, receiver, _, _, _, _| flag(receiver, INTERNAL));
rust_method!(nat_rust_io_buffer_mapped, |_, receiver, _, _, _, _| flag(receiver, MAPPED));
rust_method!(nat_rust_io_buffer_shared, |_, receiver, _, _, _, _| flag(receiver, SHARED));
rust_method!(nat_rust_io_buffer_locked_p, |_, receiver, _, _, _, _| flag(receiver, LOCKED));
rust_method!(nat_rust_io_buffer_private, |_, receiver, _, _, _, _| flag(receiver, PRIVATE));
rust_method!(nat_rust_io_buffer_readonly, |_, receiver, _, _, _, _| flag(receiver, READONLY));
rust_method!(nat_rust_io_buffer_free, buffer_free);
rust_method!(nat_rust_io_buffer_resize, buffer_resize);
rust_method!(nat_rust_io_buffer_transfer, buffer_transfer);
rust_method!(nat_rust_io_buffer_locked, buffer_locked);
rust_method!(nat_rust_io_buffer_slice, buffer_slice);
rust_method!(nat_rust_io_buffer_to_s, buffer_to_s);
rust_method!(nat_rust_io_buffer_get_string, buffer_get_string);
rust_method!(nat_rust_io_buffer_set_string, buffer_set_string);
rust_method!(nat_rust_io_buffer_get_value, buffer_get_value);
rust_method!(nat_rust_io_buffer_set_value, buffer_set_value);
rust_method!(nat_rust_io_buffer_copy, buffer_copy);
rust_method!(nat_rust_io_buffer_clear, buffer_clear);
rust_method!(nat_rust_io_buffer_read, |env, receiver, args, _, _, ne| transfer_io(env, receiver, args, 0, ne));
rust_method!(nat_rust_io_buffer_write, |env, receiver, args, _, _, ne| transfer_io(env, receiver, args, 1, ne));
rust_method!(nat_rust_io_buffer_pread, |env, receiver, args, _, _, ne| transfer_io(env, receiver, args, 2, ne));
rust_method!(nat_rust_io_buffer_pwrite, |env, receiver, args, _, _, ne| transfer_io(env, receiver, args, 3, ne));
rust_method!(nat_rust_io_buffer_each, buffer_each);
rust_method!(nat_rust_io_buffer_not, |env, receiver, _, _, _, ne| combine_into(env, receiver, None, 0, false, ne));
rust_method!(nat_rust_io_buffer_not_bang, |env, receiver, _, _, _, ne| combine_into(env, receiver, None, 0, true, ne));
rust_method!(nat_rust_io_buffer_and, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 0, false, ne));
rust_method!(nat_rust_io_buffer_or, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 1, false, ne));
rust_method!(nat_rust_io_buffer_xor, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 2, false, ne));
rust_method!(nat_rust_io_buffer_and_bang, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 0, true, ne));
rust_method!(nat_rust_io_buffer_or_bang, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 1, true, ne));
rust_method!(nat_rust_io_buffer_xor_bang, |env, receiver, args, _, _, ne| combine_into(env, receiver, Some(args.get(0)), 2, true, ne));

// An IO::Buffer is an object header followed by its BufferState. Rust lays
// the object out itself; there's no C++ class.
const BUFFER_STATE_OFFSET: usize = 48;
const BUFFER_SIZE: usize = BUFFER_STATE_OFFSET + core::mem::size_of::<BufferState>();

unsafe fn io_buffer_state(buffer: Value) -> *mut BufferState {
    (buffer.to_bits() as *const u8).wrapping_add(BUFFER_STATE_OFFSET) as *mut BufferState
}

/// IO::Buffer.allocate. The state starts zeroed: no memory and no source.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_io_buffer(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::IO_BUFFER, BUFFER_SIZE, native_exception)
        .map(|cell| Value::from_bits(cell as u64));
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let source = unsafe { (*io_buffer_state(Value::from_bits(object as u64))).source };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(source as u64), native_exception, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    release(unsafe { &mut *io_buffer_state(Value::from_bits(object as u64)) });
}
