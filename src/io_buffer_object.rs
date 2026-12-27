// IO::Buffer stores owned allocations, string-backed buffers and offset-based slices.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    integer_methods::integer_error,
    rust_call::rust_call,
    rust_method::{rust_method, Keywords, MethodArgs},
    string_object::{nat_rust_binary_encoding, string_from_bytes, string_from_slice},
    value::{coerce_value, intern_method_name, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_int, c_void, CStr};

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

#[repr(C)]
pub(crate) struct BufferState {
    base: *mut u8,
    size: usize,
    flags: u32,
    source: *mut c_void,
    offset: usize,
}

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn mmap(address: *mut c_void, length: usize, prot: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
    fn munmap(address: *mut c_void, length: usize) -> c_int;
    fn memcpy(destination: *mut c_void, source: *const c_void, count: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, count: usize) -> *mut c_void;
    fn memset(destination: *mut c_void, byte: c_int, count: usize) -> *mut c_void;
    fn read(fd: c_int, buffer: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn pread(fd: c_int, buffer: *mut c_void, count: usize, offset: i64) -> isize;
    fn pwrite(fd: c_int, buffer: *const c_void, count: usize, offset: i64) -> isize;
}

fn page_size() -> usize {
    crate::sys::sysconf(PAGE_SIZE_NAME) as usize
}

fn allocate(size: usize, flags: u32) -> *mut u8 {
    if flags & INTERNAL != 0 {
        return unsafe { calloc(size, 1) }.cast();
    }
    if flags & MAPPED != 0 {
        let base = unsafe { mmap(core::ptr::null_mut(), size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) };
        if base as isize == -1 {
            return core::ptr::null_mut();
        }
        return base.cast();
    }
    core::ptr::null_mut()
}

/// # Safety
///
/// `base` is the buffer's own allocation or mapping of `size` bytes, freed only once.
unsafe fn free_backing(base: *mut u8, size: usize, flags: u32) {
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
    unsafe { free_backing(state.base, state.size, state.flags) };
    state.base = core::ptr::null_mut();
    state.size = 0;
    state.flags = 0;
    state.source = core::ptr::null_mut();
    state.offset = 0;
}

// Slices retain their immediate parent. Resolve each offset against the
// current allocation so a resize or free cannot leave a stale pointer.
fn parent_buffer(state: &BufferState) -> Option<Value> {
    let source = Value::from_bits(state.source as u64);
    (!state.source.is_null() && !crate::object::is_string(source)).then_some(source)
}

fn is_valid(state: &mut BufferState) -> bool {
    let mut current: &BufferState = state;
    let mut offset = 0usize;
    while let Some(parent) = parent_buffer(current) {
        let source = state_of(parent);
        if current.offset > source.size || current.size > source.size.wrapping_sub(current.offset) {
            return false;
        }
        offset = offset.wrapping_add(current.offset);
        current = source;
    }
    let base = if current.source.is_null() {
        current.base
    } else {
        let length = crate::string_object::string_length_at(current.source);
        if current.offset > length || current.size > length.wrapping_sub(current.offset) {
            return false;
        }
        crate::string_object::string_bytes_address(current.source).wrapping_add(current.offset) as *mut u8
    };
    state.base = base.wrapping_add(offset);
    true
}

fn readonly(mut buffer: Value) -> bool {
    loop {
        let state = state_of(buffer);
        if state.flags & READONLY != 0 || crate::object::value_is_frozen(buffer) {
            return true;
        }
        let Some(parent) = parent_buffer(state) else { return false };
        buffer = parent;
    }
}

// Callers must not hold the reference across another `state_of` call for
// the same buffer.
fn state_of<'a>(buffer: Value) -> &'a mut BufferState {
    if !crate::object::has_object_type(buffer, &[crate::object::IO_BUFFER]) {
        crate::abort();
    }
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

fn send(env: crate::env::EnvRef, receiver: Value, method: &CStr, arguments: &[Value]) -> RubyResult<Value> {
    crate::send_with_arguments(env, receiver, method, arguments)
}

fn text(prefix: &CStr) -> RubyResult<Value> {
    crate::format_start(prefix)
}

fn buffer_class(env: crate::env::EnvRef) -> RubyResult<Value> {
    let io = crate::top_level_constant(env, c"IO")?;
    let name = intern_method_name(c"Buffer")?;
    send(env, io, c"const_get", &[name])
}

fn raise_with(env: crate::env::EnvRef, class: Value, message: Value) -> RubyResult<Value> {
    let exception = send(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)
}

// Raises IO::Buffer::<name>, such as AccessError or LockedError.
fn buffer_error<T>(env: crate::env::EnvRef, name: &CStr, message: &CStr) -> RubyResult<T> {
    let buffer = buffer_class(env)?;
    let name = intern_method_name(name)?;
    let class = send(env, buffer, c"const_get", &[name])?;
    raise_with(env, class, text(message)?)?;
    unreachable_value()
}

fn top_level_error<T>(env: crate::env::EnvRef, name: &CStr, message: Value) -> RubyResult<T> {
    let class = crate::top_level_constant(env, name)?;
    raise_with(env, class, message)?;
    unreachable_value()
}

fn unreachable_value<T>() -> RubyResult<T> {
    crate::abort()
}

// "wrong argument type X (expected Y)".
fn wrong_type<T>(env: crate::env::EnvRef, value: Value, expected: &CStr) -> RubyResult<T> {
    let message = text(c"wrong argument type ")?;
    let name = if value.is_nil() { text(c"nil")? } else { send(env, send(env, value, c"class", &[])?, c"to_s", &[])? };
    send(env, message, c"<<", &[name])?;
    send(env, message, c"<<", &[text(c" (expected ")?])?;
    send(env, message, c"<<", &[text(expected)?])?;
    send(env, message, c"<<", &[text(c")")?])?;
    top_level_error(env, c"TypeError", message)
}

// MRI's checks for sizes, offsets, and lengths: an Integer (no conversion)
// that isn't negative and fits a long.
fn non_negative(env: crate::env::EnvRef, value: Value, message: &CStr) -> RubyResult<usize> {
    if !crate::object::is_integer(value) {
        return integer_error(env, c"TypeError", c"not an Integer");
    }
    match value.as_fixnum() {
        Some(number) if number < 0 => {
            let message = text(message)?;
            top_level_error(env, c"ArgumentError", message)
        }
        Some(number) => Ok(number as usize),
        None if send(env, value, c"negative?", &[])?.is_truthy() => {
            let message = text(message)?;
            top_level_error(env, c"ArgumentError", message)
        }
        None => integer_error(env, c"RangeError", c"bignum too big to convert into `long'"),
    }
}

fn size_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<usize> {
    non_negative(env, value, c"Size can't be negative!")
}

fn offset_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<usize> {
    non_negative(env, value, c"Offset can't be negative!")
}

fn length_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<usize> {
    non_negative(env, value, c"Length can't be negative!")
}

fn flags_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<u32> {
    Ok(non_negative(env, value, c"Flags can't be negative!")? as u32 & FLAGS_MASK)
}

fn default_flags(size: usize) -> u32 {
    if size >= page_size() {
        MAPPED
    } else {
        INTERNAL
    }
}

fn allocate_storage(env: crate::env::EnvRef, class: Value) -> RubyResult<Value> {
    let buffer = buffer_class(env)?;
    let storage = send(env, buffer, c"const_get", &[intern_method_name(c"Storage")?])?;
    let klass = if class.to_bits() == buffer.to_bits() { storage } else { class };
    construct_io_buffer(klass)
}

fn allocate_into(env: crate::env::EnvRef, buffer: Value, size: usize, flags: u32) -> RubyResult<()> {
    let state = state_of(buffer);
    release(state);
    if !store_allocation(state, size, flags) {
        return buffer_error(env, c"AllocationError", c"Could not allocate buffer!");
    }
    Ok(())
}

fn assert_valid(env: crate::env::EnvRef, buffer: Value) -> RubyResult<()> {
    if !is_valid(state_of(buffer)) {
        return buffer_error(env, c"InvalidatedError", c"Buffer has been invalidated!");
    }
    Ok(())
}

fn assert_writable(env: crate::env::EnvRef, buffer: Value) -> RubyResult<()> {
    if readonly(buffer) {
        return buffer_error(env, c"AccessError", c"Buffer is not writable!");
    }
    Ok(())
}

// (offset = 0, length = size - offset) from the arguments starting at `first`.
fn span(env: crate::env::EnvRef, buffer: Value, args: MethodArgs, first: usize) -> RubyResult<(usize, usize)> {
    let offset = if args.len() > first { offset_argument(env, args.get(first))? } else { 0 };
    let size = state_of(buffer).size;
    let length = if args.len() > first.wrapping_add(1) {
        length_argument(env, args.get(first.wrapping_add(1)))?
    } else {
        size.saturating_sub(offset)
    };
    Ok((offset, length))
}

fn buffer_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    let class = buffer_class(env)?;
    if send(env, value, c"is_a?", &[class])?.is_truthy() {
        return Ok(value);
    }
    wrong_type(env, value, c"IO::Buffer")
}

fn file_descriptor(env: crate::env::EnvRef, io: Value) -> RubyResult<c_int> {
    let class = crate::top_level_constant(env, c"IO")?;
    let file = send(env, class, c"try_convert", &[io])?;
    if file.is_nil() {
        return wrong_type(env, io, c"IO");
    }
    Ok(send(env, file, c"fileno", &[])?.as_fixnum().unwrap_or(-1) as c_int)
}

fn string_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if crate::object::is_string(value) {
        return Ok(value);
    }
    crate::value::conversion_error(env, value, c"String", crate::value::ConversionError::Implicit)
}

fn binary_string(bytes: &[u8]) -> RubyResult<Value> {
    crate::string_object::string_from_slice(bytes, nat_rust_binary_encoding())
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
fn data_type(env: crate::env::EnvRef, name: Value) -> RubyResult<(&'static CStr, usize)> {
    let symbol = if crate::object::is_string(name) {
        send(env, name, c"to_sym", &[])?
    } else if crate::object::is_symbol(name) {
        name
    } else {
        let message = send(env, name, c"inspect", &[])?;
        send(env, message, c"<<", &[text(c" is not a symbol nor a string")?])?;
        return top_level_error(env, c"TypeError", message);
    };
    let mut index: usize = 0;
    while let Some(&(type_name, directive, width)) = TYPES.get(index) {
        if intern_method_name(type_name)?.to_bits() == symbol.to_bits() {
            return Ok((directive, width));
        }
        index = index.wrapping_add(1);
    }
    integer_error(env, c"ArgumentError", c"Invalid type name!")
}

fn type_extends_beyond(env: crate::env::EnvRef, offset: usize, size: usize) -> RubyResult<Value> {
    let message = text(c"Type extends beyond end of buffer! (offset=")?;
    send(env, message, c"<<", &[send(env, Value::from_fixnum(offset as i64), c"to_s", &[])?])?;
    send(env, message, c"<<", &[text(c" > size=")?])?;
    send(env, message, c"<<", &[send(env, Value::from_fixnum(size as i64), c"to_s", &[])?])?;
    send(env, message, c"<<", &[text(c")")?])?;
    top_level_error(env, c"ArgumentError", message)
}

fn get_string(env: crate::env::EnvRef, buffer: Value, offset: usize, length: usize, encoding: *mut c_void) -> RubyResult<Value> {
    assert_valid(env, buffer)?;
    let state = state_of(buffer);
    if state.base.is_null() || length == 0 {
        return string_from_slice(&[], encoding);
    }
    unsafe { string_from_bytes(state.base.wrapping_add(offset), length, encoding) }
}

// Copies `bytes` into the buffer at `offset`; does nothing if they don't fit.
fn set_bytes(buffer: Value, offset: usize, bytes: &[u8]) {
    let state = state_of(buffer);
    let fits = offset.checked_add(bytes.len()).is_some_and(|end| end <= state.size);
    if fits && !bytes.is_empty() {
        unsafe { memcpy(state.base.wrapping_add(offset).cast(), bytes.as_ptr().cast(), bytes.len()) };
    }
}

fn buffer_for(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    let string = string_argument(env, args.get(0))?;
    let buffer = allocate_storage(env, receiver)?;
    if block.is_null() {
        let copy =
            if crate::object::value_is_frozen(string) { string } else { send(env, send(env, string, c"dup", &[])?, c"freeze", &[])? };
        attach_string(buffer, copy, EXTERNAL | READONLY);
        return Ok(buffer);
    }
    let frozen = send(env, string, c"frozen?", &[])?.is_truthy();
    attach_string(buffer, string, if frozen { EXTERNAL | READONLY } else { EXTERNAL });
    let result = block.run(&[buffer]);
    release(state_of(buffer));
    result
}

fn buffer_string(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"LocalJumpError", c"no block given");
    }
    let size = non_negative(env, args.get(0), c"negative string size (or size too big)")?;
    let mut zeros = crate::byte_buffer::Bytes::new();
    zeros.extend_zeroed(size)?;
    let string = binary_string(&zeros)?;
    let buffer = allocate_storage(env, receiver)?;
    attach_string(buffer, string, EXTERNAL);
    let result = block.run(&[buffer]);
    release(state_of(buffer));
    result.map(|_| string)
}

fn attach_string(buffer: Value, string: Value, flags: u32) {
    let state = state_of(buffer);
    let pointer = string.to_bits() as *mut c_void;
    state.base = crate::string_object::string_bytes_address(pointer) as *mut u8;
    state.size = crate::string_object::string_length_at(pointer);
    state.flags = flags;
    state.source = pointer;
}

fn check_mapping_flags(env: crate::env::EnvRef, flags: u32) -> RubyResult<()> {
    if flags & SHARED != 0 && flags & PRIVATE != 0 {
        return integer_error(env, c"ArgumentError", c"Flags can't include both IO::Buffer::SHARED and IO::Buffer::PRIVATE!");
    }
    Ok(())
}

fn buffer_map(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let io = args.get(0);
    let fd = file_descriptor(env, io)?;
    let class = crate::top_level_constant(env, c"IO")?;
    let file = send(env, class, c"try_convert", &[io])?;
    let file_size = send(env, send(env, file, c"stat", &[])?, c"size", &[])?.as_fixnum().unwrap_or(0);
    if file_size <= 0 {
        return integer_error(env, c"ArgumentError", c"Invalid negative or zero file size!");
    }
    let size_given = !args.get(1).is_nil();
    let mut size = file_size as usize;
    if size_given {
        size = size_argument(env, args.get(1))?;
        if size == 0 {
            return integer_error(env, c"ArgumentError", c"Size can't be zero!");
        }
        if size > file_size as usize {
            return raise(
                env,
                c"ArgumentError",
                &[
                    Part::Text(b"Size ("),
                    Part::Unsigned(size as u64),
                    Part::Text(b") can't be larger than file size ("),
                    Part::Integer(file_size),
                    Part::Text(b")"),
                ],
            );
        }
    }
    let mut offset: i64 = 0;
    if args.len() > 2 {
        let value = coerce_value(env, args.get(2), ValueConversion::Integer)?;
        offset = value.as_fixnum().unwrap_or(i64::MAX);
        if offset < 0 {
            return raise(env, c"ArgumentError", &[Part::Text(b"Offset ("), Part::Integer(offset), Part::Text(b") can't be negative!")]);
        }
        let alignment = page_size() as i64;
        if offset.checked_rem(alignment) != Some(0) {
            return raise(
                env,
                c"ArgumentError",
                &[
                    Part::Text(b"Offset ("),
                    Part::Integer(offset),
                    Part::Text(b") must be a multiple of IO::Buffer::MAP_ALIGNMENT ("),
                    Part::Integer(alignment),
                    Part::Text(b")!"),
                ],
            );
        }
        if offset >= file_size {
            return integer_error(env, c"ArgumentError", c"Offset too large!");
        }
        let remaining = file_size.wrapping_sub(offset) as usize;
        if !size_given {
            size = remaining;
        } else if remaining < size {
            let maximum = file_size.wrapping_sub(size as i64);
            let aligned = maximum.wrapping_sub(maximum.checked_rem(alignment).unwrap_or(0));
            return raise(
                env,
                c"ArgumentError",
                &[
                    Part::Text(b"Offset ("),
                    Part::Integer(offset),
                    Part::Text(b") can't be larger than "),
                    Part::Integer(aligned),
                    Part::Text(b" for requested size ("),
                    Part::Unsigned(size as u64),
                    Part::Text(b")"),
                ],
            );
        }
    }
    let requested = if args.len() > 3 { flags_argument(env, args.get(3))? } else { 0 };
    check_mapping_flags(env, requested)?;
    if requested & INTERNAL != 0 {
        return integer_error(env, c"ArgumentError", c"IO::Buffer::INTERNAL can't be used with IO::Buffer.map!");
    }
    if requested & EXTERNAL != 0 {
        return integer_error(env, c"ArgumentError", c"IO::Buffer::EXTERNAL can't be used with IO::Buffer.map!");
    }
    let mut flags = MAPPED | (requested & READONLY);
    flags |= if requested & PRIVATE != 0 { PRIVATE } else { EXTERNAL | SHARED };
    let prot = if flags & READONLY != 0 { PROT_READ } else { PROT_READ | PROT_WRITE };
    let sharing = if flags & EXTERNAL != 0 { MAP_SHARED } else { MAP_PRIVATE };
    let base = unsafe { mmap(core::ptr::null_mut(), size, prot, sharing, fd, offset) };
    if base as isize == -1 {
        return crate::errors::raise_last_errno(env);
    }
    let buffer = allocate_storage(env, receiver)?;
    let state = state_of(buffer);
    state.base = base.cast();
    state.size = size;
    state.flags = flags;
    Ok(buffer)
}

fn buffer_initialize(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let size = if args.len() > 0 {
        size_argument(env, args.get(0))?
    } else {
        let class = send(env, receiver, c"class", &[])?;
        let name = intern_method_name(c"DEFAULT_SIZE")?;
        send(env, class, c"const_get", &[name])?.as_fixnum().unwrap_or(0) as usize
    };
    let mut flags = if args.len() > 1 { flags_argument(env, args.get(1))? } else { 0 };
    if size > 0 {
        check_mapping_flags(env, flags)?;
        if flags & EXTERNAL != 0 {
            return integer_error(env, c"ArgumentError", c"IO::Buffer::EXTERNAL can't be used with IO::Buffer.new!");
        }
        if flags & INTERNAL != 0 {
            if flags & MAPPED != 0 {
                return integer_error(env, c"ArgumentError", c"Flags can't include both IO::Buffer::INTERNAL and IO::Buffer::MAPPED!");
            }
            if flags & (SHARED | PRIVATE) != 0 {
                return integer_error(env, c"ArgumentError", c"IO::Buffer::SHARED and IO::Buffer::PRIVATE require IO::Buffer::MAPPED!");
            }
        } else if flags & MAPPED == 0 {
            flags |= if flags & (SHARED | PRIVATE) != 0 { MAPPED } else { default_flags(size) };
        }
    }
    allocate_into(env, receiver, size, flags)?;
    Ok(Value::NIL)
}

fn flag(receiver: Value, bit: u32) -> RubyResult<Value> {
    Ok(Value::from_bool(state_of(receiver).flags & bit != 0))
}

fn buffer_free(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    crate::assert_not_frozen(env, receiver)?;
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Buffer is locked!");
    }
    release(state_of(receiver));
    Ok(receiver)
}

fn buffer_resize(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    crate::assert_not_frozen(env, receiver)?;
    let new_size = size_argument(env, args.get(0))?;
    if let Some(parent) = parent_buffer(state_of(receiver)) {
        assert_valid(env, parent)?;
        let offset = state_of(receiver).offset;
        let available = state_of(parent).size;
        if offset > available {
            return buffer_error(env, c"InvalidatedError", c"Buffer has been invalidated!");
        }
        if new_size > available.wrapping_sub(offset) {
            return integer_error(env, c"ArgumentError", c"Resized slice exceeds its source buffer!");
        }
        state_of(receiver).size = new_size;
        return Ok(receiver);
    }
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Cannot resize locked buffer!");
    }
    let state = state_of(receiver);
    if state.base.is_null() {
        if new_size != 0 {
            allocate_into(env, receiver, new_size, default_flags(new_size))?;
        }
        return Ok(receiver);
    }
    if state.flags & EXTERNAL != 0 {
        return buffer_error(env, c"AccessError", c"Cannot resize external buffer!");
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
        return buffer_error(env, c"AllocationError", c"Could not allocate buffer!");
    }
    let copied = state.size.min(new_size);
    if copied > 0 {
        unsafe { memcpy(base.cast(), state.base.cast(), copied) };
    }
    unsafe { free_backing(state.base, state.size, state.flags) };
    state.base = base;
    state.size = new_size;
    state.flags = flags | (state.flags & READONLY);
    Ok(receiver)
}

fn buffer_transfer(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    crate::assert_not_frozen(env, receiver)?;
    if state_of(receiver).flags & LOCKED != 0 {
        return buffer_error(env, c"LockedError", c"Cannot transfer ownership of locked buffer!");
    }
    let target = construct_io_buffer(crate::object::real_class(receiver))?;
    let (source, destination) = (state_of(receiver), state_of(target));
    destination.base = source.base;
    destination.size = source.size;
    destination.flags = source.flags;
    destination.source = source.source;
    destination.offset = source.offset;
    source.offset = 0;
    source.base = core::ptr::null_mut();
    source.size = 0;
    source.flags = 0;
    source.source = core::ptr::null_mut();
    Ok(target)
}

fn lock_owner(mut buffer: Value) -> Value {
    while let Some(parent) = parent_buffer(state_of(buffer)) {
        buffer = parent;
    }
    buffer
}

fn buffer_locked(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    if block.is_null() {
        return integer_error(env, c"LocalJumpError", c"no block given");
    }
    assert_valid(env, receiver)?;
    let owner = lock_owner(receiver);
    if state_of(owner).flags & LOCKED != 0 {
        return block.run(&[receiver]);
    }
    state_of(owner).flags |= LOCKED;
    let result = block.run(&[receiver]);
    state_of(owner).flags &= !LOCKED;
    result
}

fn buffer_advance(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    crate::assert_not_frozen(env, receiver)?;
    let amount = non_negative(env, args.get(0), c"Amount can't be negative!")?;
    assert_valid(env, receiver)?;
    let state = state_of(receiver);
    if state.source.is_null() {
        return buffer_error(env, c"AccessError", c"Cannot advance an owning buffer!");
    }
    if amount > state.size {
        return integer_error(env, c"ArgumentError", c"Advance amount exceeds buffer size!");
    }
    state.offset = state.offset.wrapping_add(amount);
    state.size = state.size.wrapping_sub(amount);
    Ok(receiver)
}

fn buffer_bit_count(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let (offset, length) = span(env, receiver, args, 0)?;
    assert_valid(env, receiver)?;
    let state = state_of(receiver);
    if offset > state.size || length > state.size.wrapping_sub(offset) {
        return integer_error(env, c"ArgumentError", c"Specified offset+length exceeds source size!");
    }
    if length == 0 {
        return Ok(Value::from_fixnum(0));
    }
    // The validated span is nonempty and no Ruby code runs while it is borrowed.
    let bytes = unsafe { core::slice::from_raw_parts(state.base.wrapping_add(offset), length) };
    Ok(Value::from_fixnum(bytes.iter().map(|byte| i64::from(byte.count_ones())).sum()))
}

fn buffer_slice(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let (offset, length) = span(env, receiver, args, 0)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return integer_error(env, c"ArgumentError", c"Specified offset+length exceeds source size!");
    }
    let class = send(env, buffer_class(env)?, c"const_get", &[intern_method_name(c"Slice")?])?;
    let target = construct_io_buffer(class)?;
    let slice = state_of(target);
    slice.size = length;
    slice.offset = offset;
    slice.source = receiver.to_bits() as *mut c_void;
    Ok(target)
}

fn buffer_to_s(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    get_string(env, receiver, 0, state_of(receiver).size, nat_rust_binary_encoding())
}

fn buffer_get_string(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    assert_valid(env, receiver)?;
    let (offset, length) = span(env, receiver, args, 0)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds source size!");
    }
    let encoding = if args.get(2).is_nil() {
        nat_rust_binary_encoding()
    } else {
        let class = crate::top_level_constant(env, c"Encoding")?;
        send(env, class, c"find", &[args.get(2)])?.to_bits() as *mut c_void
    };
    get_string(env, receiver, offset, length, encoding)
}

fn buffer_set_string(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    assert_writable(env, receiver)?;
    assert_valid(env, receiver)?;
    let source = string_argument(env, args.get(0))?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1))? } else { 0 };
    let source_offset = if args.len() > 3 { offset_argument(env, args.get(3))? } else { 0 };
    let source = source.to_bits() as *mut c_void;
    let available = crate::string_object::string_length_at(source).saturating_sub(source_offset);
    let length = if args.len() > 2 { length_argument(env, args.get(2))?.min(available) } else { available };
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds target size!");
    }
    // set_bytes only copies raw memory, so it can run under the string's lock.
    crate::string_object::with_string_bytes(source, |bytes| {
        set_bytes(receiver, offset, bytes.get(source_offset..source_offset.wrapping_add(length)).unwrap_or(&[]));
    });
    Ok(Value::from_fixnum(length as i64))
}

fn get_value(env: crate::env::EnvRef, receiver: Value, name: Value, offset: Value) -> RubyResult<Value> {
    assert_valid(env, receiver)?;
    let (directive, width) = data_type(env, name)?;
    let offset = offset_argument(env, offset)?;
    let size = state_of(receiver).size;
    if offset.wrapping_add(width) > size {
        return type_extends_beyond(env, offset, size);
    }
    let bytes = get_string(env, receiver, offset, width, nat_rust_binary_encoding())?;
    send(env, bytes, c"unpack1", &[text(directive)?])
}

fn buffer_get_values(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let Some(types) = Gc::<ArrayObject>::from_value(args.get(0)) else { return wrong_type(env, args.get(0), c"Array") };
    let mut offset = offset_argument(env, args.get(1))?;
    let (values, result) = Gc::<ArrayObject>::create(types.len())?;
    for index in 0..types.len() {
        let Some(name) = types.get(index) else { break };
        let (directive, width) = data_type(env, name)?;
        if offset.saturating_add(width) > state_of(receiver).size {
            return type_extends_beyond(env, offset, state_of(receiver).size);
        }
        let bytes = get_string(env, receiver, offset, width, nat_rust_binary_encoding())?;
        let value = send(env, bytes, c"unpack1", &[text(directive)?])?;
        values.push(value);
        offset = offset.wrapping_add(width);
    }
    Ok(result)
}

fn buffer_get_value(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    get_value(env, receiver, args.get(0), args.get(1))
}

fn buffer_set_value(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    assert_writable(env, receiver)?;
    assert_valid(env, receiver)?;
    let (directive, width) = data_type(env, args.get(0))?;
    let offset = offset_argument(env, args.get(1))?;
    let size = state_of(receiver).size;
    if offset.wrapping_add(width) > size {
        return type_extends_beyond(env, offset, size);
    }
    let (_, values) = Gc::<ArrayObject>::create(1)?;
    send(env, values, c"<<", &[args.get(2)])?;
    let packed = send(env, values, c"pack", &[text(directive)?])?;
    crate::string_object::with_string_bytes(packed.to_bits() as *mut c_void, |bytes| {
        set_bytes(receiver, offset, bytes.get(..width).unwrap_or(bytes));
    });
    Ok(Value::from_fixnum(offset.wrapping_add(width) as i64))
}

fn buffer_copy(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    assert_writable(env, receiver)?;
    assert_valid(env, receiver)?;
    let source = buffer_argument(env, args.get(0))?;
    assert_valid(env, source)?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1))? } else { 0 };
    let source_offset = if args.len() > 3 { offset_argument(env, args.get(3))? } else { 0 };
    let source_size = state_of(source).size;
    if source_offset > source_size {
        return integer_error(env, c"ArgumentError", c"The given source offset is bigger than the source itself!");
    }
    let length = if args.get(2).is_nil() { source_size.wrapping_sub(source_offset) } else { length_argument(env, args.get(2))? };
    if source_offset.wrapping_add(length) > source_size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds source size!");
    }
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds target size!");
    }
    if length > 0 {
        let from = state_of(source).base.wrapping_add(source_offset);
        unsafe { memmove(state_of(receiver).base.wrapping_add(offset).cast(), from.cast(), length) };
    }
    Ok(Value::from_fixnum(length as i64))
}

fn buffer_clear(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    assert_writable(env, receiver)?;
    assert_valid(env, receiver)?;
    let fill = if args.len() > 0 { non_negative(env, args.get(0), c"Value can't be negative!")? & 0xff } else { 0 };
    let (offset, length) = span(env, receiver, args, 1)?;
    if offset.wrapping_add(length) > state_of(receiver).size {
        return buffer_error(env, c"AccessError", c"Specified offset+length exceeds buffer size!");
    }
    if length > 0 {
        unsafe { memset(state_of(receiver).base.wrapping_add(offset).cast(), fill as c_int, length) };
    }
    Ok(receiver)
}

// read, write, pread, and pwrite: (io, [from,] length = size - offset, offset = 0).
// Returns the byte count, or the negated errno.
fn transfer_io(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, kind: u8) -> RubyResult<Value> {
    let positioned = kind >= 2;
    if kind == 0 || kind == 2 {
        assert_writable(env, receiver)?;
    }
    assert_valid(env, receiver)?;
    let first: usize = if positioned { 2 } else { 1 };
    let offset = if args.len() > first.wrapping_add(1) { offset_argument(env, args.get(first.wrapping_add(1)))? } else { 0 };
    let size = state_of(receiver).size;
    let length = if args.len() > first { length_argument(env, args.get(first))? } else { size.saturating_sub(offset) };
    if offset.wrapping_add(length) > size {
        return integer_error(env, c"ArgumentError", c"Specified offset+length exceeds buffer size!");
    }
    let fd = file_descriptor(env, args.get(0))?;
    let from = if positioned { coerce_value(env, args.get(1), ValueConversion::Integer)?.as_fixnum().unwrap_or(0) } else { 0 };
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
        return Ok(Value::from_fixnum((crate::sys::errno() as i64).wrapping_neg()));
    }
    Ok(Value::from_fixnum(result as i64))
}

fn buffer_each(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    let name = if args.len() > 0 { args.get(0) } else { intern_method_name(c"U8")? };
    let name = if crate::object::is_string(name) { send(env, name, c"to_sym", &[])? } else { name };
    if block.is_null() {
        let mut arguments = [intern_method_name(c"each")?, name, Value::NIL, Value::NIL];
        let count = args.len().max(1).wrapping_add(1).min(arguments.len());
        let mut index: usize = 1;
        while index < args.len() && index < 3 {
            if let Some(slot) = arguments.get_mut(index.wrapping_add(1)) {
                *slot = args.get(index);
            }
            index = index.wrapping_add(1);
        }
        let used = arguments.get(..count).unwrap_or(&arguments);
        return send(env, receiver, c"enum_for", used);
    }
    assert_valid(env, receiver)?;
    let (_, width) = data_type(env, name)?;
    let offset = if args.len() > 1 { offset_argument(env, args.get(1))? } else { 0 };
    let count = if args.len() > 2 {
        length_argument(env, args.get(2))?
    } else {
        state_of(receiver).size.saturating_sub(offset).checked_div(width).unwrap_or(0)
    };
    let runner = block;
    let mut index: usize = 0;
    while index < count {
        let current = offset.wrapping_add(index.wrapping_mul(width));
        let value = get_value(env, receiver, name, Value::from_fixnum(current as i64))?;
        runner.run(&[Value::from_fixnum(current as i64), value])?;
        index = index.wrapping_add(1);
    }
    Ok(receiver)
}

// ~, &, |, and ^ return a new buffer; not!, and!, or!, and xor! work in place.
fn combine_into(env: crate::env::EnvRef, receiver: Value, mask: Option<Value>, kind: usize, in_place: bool) -> RubyResult<Value> {
    if in_place {
        assert_writable(env, receiver)?;
    }
    assert_valid(env, receiver)?;
    let mask = match mask {
        Some(mask) => {
            let mask = buffer_argument(env, mask)?;
            assert_valid(env, mask)?;
            if state_of(mask).size == 0 {
                return buffer_error(env, c"MaskError", c"Zero-length mask given!");
            }
            if in_place && state_of(receiver).size > 0 {
                let start = state_of(receiver).base as usize;
                let other = state_of(mask).base as usize;
                if start < other.saturating_add(state_of(mask).size) && other < start.saturating_add(state_of(receiver).size) {
                    return buffer_error(env, c"MaskError", c"Mask overlaps source buffer!");
                }
            }
            Some(mask)
        }
        None => None,
    };
    let size = state_of(receiver).size;
    let target = if in_place {
        receiver
    } else {
        let target = allocate_storage(env, buffer_class(env)?)?;
        if size == 0 {
            return Ok(target);
        }
        allocate_into(env, target, size, default_flags(size))?;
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

rust_call!(nat_rust_io_buffer_page_size, |_, _, _| Ok(Value::from_fixnum(page_size() as i64)));
rust_call!(nat_rust_io_buffer_host_little_endian, |_, _, _| Ok(Value::from_bool(cfg!(target_endian = "little"))));

rust_method!(nat_rust_io_buffer_for, buffer_for);
rust_method!(nat_rust_io_buffer_string, buffer_string);
rust_method!(nat_rust_io_buffer_map, buffer_map);
rust_method!(nat_rust_io_buffer_initialize, buffer_initialize);
rust_method!(nat_rust_io_buffer_source, |_, receiver, _, _, _| {
    let source = state_of(receiver).source;
    Ok(if source.is_null() { Value::NIL } else { Value::from_bits(source as u64) })
});
rust_method!(nat_rust_io_buffer_advance, buffer_advance);
rust_method!(nat_rust_io_buffer_bit_count, buffer_bit_count);
rust_method!(nat_rust_io_buffer_get_values, buffer_get_values);
rust_method!(nat_rust_io_buffer_size, |_, receiver, _, _, _| Ok(Value::from_fixnum(state_of(receiver).size as i64)));
rust_method!(nat_rust_io_buffer_null, |_, receiver, _, _, _| {
    let state = state_of(receiver);
    Ok(Value::from_bool(!is_valid(state) || state.base.is_null()))
});
rust_method!(nat_rust_io_buffer_empty, |_, receiver, _, _, _| Ok(Value::from_bool(state_of(receiver).size == 0)));
rust_method!(nat_rust_io_buffer_valid, |_, receiver, _, _, _| Ok(Value::from_bool(is_valid(state_of(receiver)))));
rust_method!(nat_rust_io_buffer_external, |_, receiver, _, _, _| flag(receiver, EXTERNAL));
rust_method!(nat_rust_io_buffer_internal, |_, receiver, _, _, _| flag(receiver, INTERNAL));
rust_method!(nat_rust_io_buffer_mapped, |_, receiver, _, _, _| flag(receiver, MAPPED));
rust_method!(nat_rust_io_buffer_shared, |_, receiver, _, _, _| flag(receiver, SHARED));
rust_method!(nat_rust_io_buffer_locked_p, |_, receiver, _, _, _| flag(lock_owner(receiver), LOCKED));
rust_method!(nat_rust_io_buffer_private, |_, receiver, _, _, _| flag(receiver, PRIVATE));
rust_method!(nat_rust_io_buffer_readonly, |_, receiver, _, _, _| Ok(Value::from_bool(readonly(receiver))));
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
rust_method!(nat_rust_io_buffer_read, |env, receiver, args, _, _| transfer_io(env, receiver, args, 0));
rust_method!(nat_rust_io_buffer_write, |env, receiver, args, _, _| transfer_io(env, receiver, args, 1));
rust_method!(nat_rust_io_buffer_pread, |env, receiver, args, _, _| transfer_io(env, receiver, args, 2));
rust_method!(nat_rust_io_buffer_pwrite, |env, receiver, args, _, _| transfer_io(env, receiver, args, 3));
rust_method!(nat_rust_io_buffer_each, buffer_each);
rust_method!(nat_rust_io_buffer_not, |env, receiver, _, _, _| combine_into(env, receiver, None, 0, false));
rust_method!(nat_rust_io_buffer_not_bang, |env, receiver, _, _, _| combine_into(env, receiver, None, 0, true));
rust_method!(nat_rust_io_buffer_and, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 0, false));
rust_method!(nat_rust_io_buffer_or, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 1, false));
rust_method!(nat_rust_io_buffer_xor, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 2, false));
rust_method!(nat_rust_io_buffer_and_bang, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 0, true));
rust_method!(nat_rust_io_buffer_or_bang, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 1, true));
rust_method!(nat_rust_io_buffer_xor_bang, |env, receiver, args, _, _| combine_into(env, receiver, Some(args.get(0)), 2, true));

// An IO::Buffer is an object header followed by its BufferState. Rust lays
// the object out itself; there's no C++ class.
#[repr(C)]
struct BufferObject {
    base: crate::object::RObject,
    state: BufferState,
}

unsafe impl crate::object::ObjectType for BufferObject {
    const TYPE: core::ffi::c_int = crate::object::IO_BUFFER;
}

const _: () = assert!(core::mem::offset_of!(BufferObject, state) == 48);
const BUFFER_SIZE: usize = core::mem::size_of::<BufferObject>();

fn io_buffer_state(buffer: Value) -> *mut BufferState {
    let Some(object) = crate::object::Gc::<BufferObject>::from_value_of_types(buffer, &[crate::object::IO_BUFFER]) else { crate::abort() };
    unsafe { core::ptr::addr_of_mut!((*object.as_ptr()).state) as *mut BufferState }
}

pub(crate) fn copy_buffer(env: crate::env::EnvRef, source: Value) -> RubyResult<Value> {
    let copy = construct_io_buffer(crate::object::real_class(source))?;
    assert_valid(env, source)?;
    if parent_buffer(state_of(source)).is_some() {
        let original = state_of(source);
        let slice = state_of(copy);
        slice.source = original.source;
        slice.offset = original.offset;
        slice.size = original.size;
        return Ok(copy);
    }
    let size = state_of(source).size;
    allocate_into(env, copy, size, default_flags(size))?;
    if size > 0 {
        unsafe { memcpy(state_of(copy).base.cast(), state_of(source).base.cast(), size) };
    }
    Ok(copy)
}

/// IO::Buffer.allocate. The state starts zeroed: no memory and no source.
pub(crate) fn construct_io_buffer(klass: Value) -> RubyResult<Value> {
    crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::IO_BUFFER, BUFFER_SIZE)
        .map(|cell| Value::from_bits(cell as u64))
}

/// # Safety
///
/// `object` is a live IO::Buffer cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let source = unsafe { (*io_buffer_state(Value::from_bits(object as u64))).source };
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(source as u64)) }
}

/// # Safety
///
/// `object` is a IO::Buffer cell being freed; nothing uses it afterward.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    release(unsafe { &mut *io_buffer_state(Value::from_bits(object as u64)) });
}
