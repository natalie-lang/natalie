// Descriptor primitives behind the IO methods in src/io.rb. The C++
// IoObject embeds the state below so the collector can trace its
// encodings and path.

use crate::{
    rust_call::rust_call,
    rust_method::{rust_method, Keywords, MethodArgs},
    array_packer::pack_argument_error_status,
    assert_not_frozen,
    byte_buffer::Bytes,
    env::raise_prepared,
    integer_methods::integer_error,
    read_global,
    send_with_arguments,
    string_object::string_from_bytes,
    top_level_constant,
    value::intern_method_name,
    string_object::nat_rust_binary_encoding,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

const FMODE_READABLE: c_int = 0x1;
const FMODE_SYNC: c_int = 0x4;
const F_GETFD: c_int = 1;
const F_GETFL: c_int = 3;
const FD_CLOEXEC: c_int = 1;
const O_ACCMODE: c_int = 3;
const O_WRONLY: c_int = 1;
const O_RDONLY: c_int = 0;
#[cfg(target_os = "macos")]
const FIONREAD: core::ffi::c_ulong = 0x4004_667f;
#[cfg(not(target_os = "macos"))]
const FIONREAD: core::ffi::c_ulong = 0x541b;
const F_SETFL: c_int = 4;
const EINTR: c_int = 4;
#[cfg(target_os = "macos")]
const EAGAIN: c_int = 35;
#[cfg(not(target_os = "macos"))]
const EAGAIN: c_int = 11;
#[cfg(target_os = "macos")]
const O_NONBLOCK: c_int = 0x4;
#[cfg(not(target_os = "macos"))]
const O_NONBLOCK: c_int = 0x800;

// An IO or File is an object header followed by its IoState. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
pub(crate) struct IoState {
    external_encoding: *mut c_void,
    internal_encoding: *mut c_void,
    path: *mut c_void,
    read_buffer: *mut c_void,
    fileptr: *mut c_void,
    fmode: c_int,
    fileno: c_int,
    pid: c_int,
    lineno: c_int,
    closed: bool,
    autoclose: bool,
}

extern "C" {
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    fn fsync(fd: c_int) -> c_int;
    #[cfg(not(target_os = "macos"))]
    fn fdatasync(fd: c_int) -> c_int;
    #[cfg(not(target_os = "macos"))]
    fn posix_fadvise(fd: c_int, offset: i64, length: i64, advice: c_int) -> c_int;
    fn isatty(fd: c_int) -> c_int;
    fn write(fd: c_int, buffer: *const c_void, count: usize) -> isize;
    fn pread(fd: c_int, buffer: *mut c_void, count: usize, offset: i64) -> isize;
    fn ioctl(fd: c_int, request: core::ffi::c_ulong, ...) -> c_int;
    fn pwrite(fd: c_int, buffer: *const c_void, count: usize, offset: i64) -> isize;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut c_int;
    fn read(fd: c_int, buffer: *mut c_void, count: usize) -> isize;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn close(fd: c_int) -> c_int;
    fn select(count: c_int, read: *mut FdSet, write: *mut FdSet, error: *mut FdSet, timeout: *mut Timeout) -> c_int;
    fn nat_rust_thread_wake_pipe() -> c_int;
    fn nat_rust_thread_clear_wake_pipe();
    fn nat_rust_thread_set_sleeping(sleeping: bool);
    fn nat_rust_thread_deliver_blocking(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn dup(fd: c_int) -> c_int;
    fn dup2(fd: c_int, target: c_int) -> c_int;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn pipe(descriptors: *mut c_int) -> c_int;
    fn nat_rust_env_warn_message(env: *mut c_void, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_io_open_process(
        env: *mut c_void, command: Value, mode: Value, fd: *mut c_int, pid: *mut c_int, fileptr: *mut *mut c_void,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_thread_wake_all();
    fn nat_rust_io_close_process(env: *mut c_void, fileptr: *mut c_void, pid: c_int, result: *mut c_int, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

fn errno_value() -> Value {
    Value::from_fixnum((unsafe { errno_location().read() } as i64).wrapping_neg())
}

fn errno() -> c_int {
    unsafe { errno_location().read() }
}

fn string_span(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
}

fn check_open(env: *mut c_void, state: &IoState, native_exception: *mut c_void) -> RubyResult<()> {
    if state.closed {
        return integer_error(env, c"IOError", c"closed stream", native_exception);
    }
    Ok(())
}

// Writes every byte, retrying after EINTR and EAGAIN. Returns the byte count
// or the negated errno.
fn write_all(fd: c_int, bytes: *const u8, length: usize) -> i64 {
    let mut written: usize = 0;
    while written < length {
        let result = unsafe { write(fd, bytes.wrapping_add(written).cast(), length.wrapping_sub(written)) };
        if result < 0 {
            let code = errno();
            if code == EINTR || code == EAGAIN {
                continue;
            }
            return (code as i64).wrapping_neg();
        }
        written = written.wrapping_add(result as usize);
    }
    written as i64
}

fn single_write(fd: c_int, string: Value, skip_empty: bool) -> Value {
    let (bytes, length) = string_span(string);
    if length == 0 && skip_empty {
        return Value::from_fixnum(0);
    }
    let result = unsafe { write(fd, bytes.cast(), length) };
    if result < 0 { errno_value() } else { Value::from_fixnum(result as i64) }
}

// The byte offset of `needle` in `haystack`, ignoring encodings.
fn byte_index(haystack: Value, needle: Value, start: usize) -> Option<usize> {
    let (bytes, length) = string_span(haystack);
    let (pattern, pattern_length) = string_span(needle);
    if pattern_length > length {
        return None;
    }
    let mut offset = start;
    let last = length.wrapping_sub(pattern_length);
    while offset <= last {
        let mut matched: usize = 0;
        while matched < pattern_length
            && unsafe { bytes.wrapping_add(offset.wrapping_add(matched)).read() }
                == unsafe { pattern.wrapping_add(matched).read() }
        {
            matched = matched.wrapping_add(1);
        }
        if matched == pattern_length {
            return Some(offset);
        }
        offset = offset.wrapping_add(1);
    }
    None
}

fn binary_string(bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    string_from_bytes(bytes, length, unsafe { nat_rust_binary_encoding() }, native_exception)
}

fn append_raw(output: &mut Bytes, bytes: *const u8, length: usize) {
    let mut index = 0;
    while index < length {
        output.push(unsafe { bytes.wrapping_add(index).read() });
        index = index.wrapping_add(1);
    }
}

fn push_decimal(output: &mut Bytes, number: i64) {
    if number < 0 {
        output.push(b'-');
    }
    let start = output.length;
    let mut rest = number.unsigned_abs();
    loop {
        output.push(b'0'.wrapping_add((rest % 10) as u8));
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    output.reverse_from(start);
}

// Converts a read length the way MRI does for `read`, `readpartial`, and
// `read_nonblock`.
fn read_length(env: *mut c_void, length: Value, native_exception: *mut c_void) -> RubyResult<usize> {
    let integer = coerce_value(env, length, ValueConversion::Integer, native_exception)?;
    let Some(count) = integer.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'unsigned long'", native_exception);
    };
    if count < 0 {
        let mut message = Bytes::new();
        message.extend(b"negative length ");
        push_decimal(&mut message, count);
        message.extend(b" given");
        let mut detail = 0;
        let status = unsafe {
            pack_argument_error_status(env, message.data.cast(), message.length, native_exception, &mut detail)
        };
        crate::read_outcome(status, detail)?;
    }
    Ok(count as usize)
}

fn output_buffer(env: *mut c_void, buffer: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if buffer.is_nil() {
        return Ok(buffer);
    }
    let buffer = coerce_value(env, buffer, ValueConversion::String, native_exception)?;
    assert_not_frozen(env, buffer, native_exception)?;
    Ok(buffer)
}

// Returns `bytes` in the caller's buffer, keeping its encoding, or in a new
// binary String.
fn deliver(buffer: Value, bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    if buffer.is_nil() {
        return binary_string(bytes, length, native_exception);
    }
    unsafe { set_string_bytes(buffer, bytes, length) };
    Ok(buffer)
}

fn raise_named(env: *mut c_void, class: &core::ffi::CStr, arguments: &[Value], native_exception: *mut c_void) -> RubyResult<Value> {
    let io = top_level_constant(env, c"IO", native_exception)?;
    let name = intern_method_name(class, native_exception)?;
    let class = send_with_arguments(env, io, c"const_get", &[name], native_exception)?;
    let exception = send_with_arguments(env, class, c"new", arguments, native_exception)?;
    unsafe { raise_prepared(env, exception.to_bits(), native_exception) }
}

fn raise_errno(env: *mut c_void, code: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let class = top_level_constant(env, c"SystemCallError", native_exception)?;
    let exception = send_with_arguments(env, class, c"exception", &[Value::from_fixnum(code as i64)], native_exception)?;
    unsafe { raise_prepared(env, exception.to_bits(), native_exception) }
}

// read(2) reports EBADF on a write-only descriptor, which Ruby reports as
// an IOError.
fn read_failed(env: *mut c_void, receiver: Value, code: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let name = intern_method_name(c"@read_closed", native_exception)?;
    let read_closed = send_with_arguments(env, receiver, c"instance_variable_get", &[name], native_exception)?;
    let state = unsafe { &*io_state(receiver) };
    if read_closed.is_truthy() || unsafe { fcntl(state.fileno, F_GETFL) } & O_ACCMODE == O_WRONLY {
        return integer_error(env, c"IOError", c"not opened for reading", native_exception);
    }
    raise_errno(env, code, native_exception)
}

fn end_of_file<T>(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    integer_error(env, c"EOFError", c"end of file reached", native_exception)
}

// Reads up to `count` bytes once, waiting for input unless `nonblock` is
// set. Returns the byte count or the errno.
fn read_once(
    env: *mut c_void, receiver: Value, output: &mut Bytes, count: usize, nonblock: bool, native_exception: *mut c_void,
) -> RubyResult<Result<usize, c_int>> {
    let start = output.length;
    let mut index = 0;
    while index < count {
        output.push(0);
        index = index.wrapping_add(1);
    }
    let target = output.data.wrapping_add(start);
    let result = if nonblock {
        let state = unsafe { &*io_state(receiver) };
        let flags = unsafe { fcntl(state.fileno, F_GETFL) };
        if flags >= 0 && flags & O_NONBLOCK == 0 {
            unsafe { fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK) };
        }
        let result = unsafe { read(state.fileno, target.cast(), count) };
        if result < 0 { Err(errno()) } else { Ok(result as usize) }
    } else {
        blocking_read(env, receiver, target, count, native_exception)?
    };
    match result {
        Ok(length) => {
            output.truncate(start.wrapping_add(length));
            Ok(Ok(length))
        }
        Err(code) => {
            output.truncate(start);
            Ok(Err(code))
        }
    }
}

// Moves up to `count` read-ahead bytes into `output`.
fn drain_pending(receiver: Value, output: &mut Bytes, count: usize) {
    let state = unsafe { &*io_state(receiver) };
    if state.read_buffer.is_null() {
        return;
    }
    let pending = Value::from_bits(state.read_buffer as u64);
    let (bytes, length) = string_span(pending);
    let taken = length.min(count);
    append_raw(output, bytes, taken);
    let mut rest = Bytes::new();
    append_raw(&mut rest, bytes.wrapping_add(taken), length.wrapping_sub(taken));
    unsafe { set_string_bytes(pending, rest.data, rest.length) };
}

fn check_readable_mode(env: *mut c_void, receiver: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let state = unsafe { &*io_state(receiver) };
    check_open(env, state, native_exception)?;
    if state.fmode & FMODE_READABLE == 0 {
        return integer_error(env, c"IOError", c"not opened for reading", native_exception);
    }
    Ok(())
}

unsafe fn partial_read(
    env: *mut c_void, receiver: Value, args: MethodArgs, nonblock: bool, raise_exceptions: bool,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let count = read_length(env, args.get(0), native_exception)?;
    let buffer = output_buffer(env, args.get(1), native_exception)?;
    check_readable_mode(env, receiver, native_exception)?;

    let mut output = Bytes::new();
    drain_pending(receiver, &mut output, count);
    if output.length > 0 || count == 0 {
        return deliver(buffer, output.data, output.length, native_exception);
    }
    match read_once(env, receiver, &mut output, count, nonblock, native_exception)? {
        Err(code) if nonblock && code == EAGAIN => {
            if !raise_exceptions {
                return intern_method_name(c"wait_readable", native_exception);
            }
            raise_named(env, c"EAGAINWaitReadable", &[], native_exception)
        }
        Err(code) => read_failed(env, receiver, code, native_exception),
        Ok(0) => {
            if !raise_exceptions {
                return Ok(Value::NIL);
            }
            if !buffer.is_nil() {
                unsafe { set_string_bytes(buffer, core::ptr::null(), 0) };
            }
            end_of_file(env, native_exception)
        }
        Ok(_) => deliver(buffer, output.data, output.length, native_exception),
    }
}

unsafe fn read_io(env: *mut c_void, receiver: Value, args: MethodArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let state = unsafe { &*io_state(receiver) };
    check_open(env, state, native_exception)?;
    let buffer = output_buffer(env, args.get(1), native_exception)?;
    let length = args.get(0);
    let mut output = Bytes::new();

    if !length.is_nil() {
        let count = read_length(env, length, native_exception)?;
        drain_pending(receiver, &mut output, count);
        if output.length < count {
            let wanted = count.wrapping_sub(output.length);
            if let Err(code) = read_once(env, receiver, &mut output, wanted, false, native_exception)? {
                return read_failed(env, receiver, code, native_exception);
            }
        }
        if output.length == 0 && count != 0 {
            if !buffer.is_nil() {
                unsafe { set_string_bytes(buffer, core::ptr::null(), 0) };
            }
            return Ok(Value::NIL);
        }
        return deliver(buffer, output.data, output.length, native_exception);
    }

    drain_pending(receiver, &mut output, usize::MAX);
    let mut first = true;
    loop {
        match read_once(env, receiver, &mut output, READ_CHUNK, false, native_exception)? {
            Err(code) if first => return read_failed(env, receiver, code, native_exception),
            Err(code) => return raise_errno(env, code, native_exception),
            Ok(0) => break,
            Ok(_) => first = false,
        }
    }
    if !buffer.is_nil() {
        unsafe { set_string_bytes(buffer, output.data, output.length) };
        return Ok(buffer);
    }
    // IO#external_encoding falls back to the default external encoding.
    let encoding = send_with_arguments(env, receiver, c"external_encoding", &[], native_exception)?;
    let encoding = if encoding.is_nil() { crate::string_object::utf8_encoding() } else { encoding.to_bits() as *mut c_void };
    string_from_bytes(output.data, output.length, encoding, native_exception)
}

const READ_CHUNK: usize = 65_536;

unsafe fn write_objects(env: *mut c_void, receiver: Value, args: MethodArgs, native_exception: *mut c_void) -> RubyResult<Value> {
    let count = args.len();
    let mut total: i64 = 0;
    let mut index = 0;
    while index < count {
        let state = unsafe { &mut *io_state(receiver) };
        check_open(env, state, native_exception)?;
        let object = args.get(index);
        let string = coerce_value(env, object, ValueConversion::Stringify, native_exception)?;
        let (bytes, length) = string_span(string);
        if length != 0 {
            let state = unsafe { &mut *io_state(receiver) };
            let result = write_all(state.fileno, bytes, length);
            if result < 0 {
                write_failed(env, receiver, result.wrapping_neg() as c_int, native_exception)?;
            }
            if state.fmode & FMODE_SYNC != 0 {
                unsafe { fsync(state.fileno) };
            }
            total = total.wrapping_add(result);
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::from_fixnum(total))
}


unsafe fn io_read(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    unsafe { read_io(env, receiver, args, ne) }
}

unsafe fn io_readpartial(
    env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: *mut c_void,
) -> RubyResult<Value> {
    unsafe { partial_read(env, receiver, args, false, true, ne) }
}

// Keywords: exception.
unsafe fn io_read_nonblock(
    env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: *mut c_void,
) -> RubyResult<Value> {
    let raise_exceptions = keywords.get(0).map_or(true, |value| value.is_truthy());
    unsafe { partial_read(env, receiver, args, true, raise_exceptions, ne) }
}

unsafe fn io_write(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: *mut c_void) -> RubyResult<Value> {
    unsafe { write_objects(env, receiver, args, ne) }
}

rust_method!(nat_rust_io_read, io_read);
rust_method!(nat_rust_io_readpartial, io_readpartial);
rust_method!(nat_rust_io_read_nonblock, io_read_nonblock);
rust_method!(nat_rust_io_write, io_write);

fn state_of<'a>(receiver: Value) -> &'a mut IoState {
    unsafe { &mut *io_state(receiver) }
}

fn open_state<'a>(env: *mut c_void, receiver: Value, ne: *mut c_void) -> RubyResult<&'a mut IoState> {
    let state = state_of(receiver);
    check_open(env, state, ne)?;
    Ok(state)
}

// Open, and readable by its descriptor's access mode.
fn reading_state<'a>(env: *mut c_void, receiver: Value, ne: *mut c_void) -> RubyResult<&'a mut IoState> {
    let state = open_state(env, receiver, ne)?;
    if unsafe { fcntl(state.fileno, F_GETFL) } & O_ACCMODE == O_WRONLY {
        return integer_error(env, c"IOError", c"not opened for reading", ne);
    }
    Ok(state)
}

fn native_long(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer, ne)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", ne),
    }
}

// An Integer argument that must fit a C int, as MRI's NUM2INT checks.
fn native_int(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<i64> {
    let number = native_long(env, value, ne)?;
    if number < i32::MIN as i64 {
        return integer_error(env, c"RangeError", c"integer too small to convert to 'int'", ne);
    }
    if number > i32::MAX as i64 {
        return integer_error(env, c"RangeError", c"integer too big to convert to 'int'", ne);
    }
    Ok(number)
}

fn write_failed(env: *mut c_void, receiver: Value, code: c_int, ne: *mut c_void) -> RubyResult<Value> {
    let name = intern_method_name(c"@write_closed", ne)?;
    let write_closed = send_with_arguments(env, receiver, c"instance_variable_get", &[name], ne)?;
    let state = state_of(receiver);
    if write_closed.is_truthy() || unsafe { fcntl(state.fileno, F_GETFL) } & O_ACCMODE == O_RDONLY {
        return integer_error(env, c"IOError", c"not opened for writing", ne);
    }
    raise_errno(env, code, ne)
}

// Replaces a buffer String's bytes. Allocation failure aborts, as it did in
// the C++ helper this replaced.
unsafe fn set_string_bytes(string: Value, bytes: *const u8, length: usize) {
    if crate::string_object::set_bytes(string.to_bits() as *mut c_void, if bytes.is_null() { b"".as_ptr() } else { bytes }, length, core::ptr::null_mut()).is_err() {
        extern "C" {
            fn abort() -> !;
        }
        unsafe { abort() };
    }
}

fn pending_buffer(receiver: Value, ne: *mut c_void) -> RubyResult<Value> {
    if state_of(receiver).read_buffer.is_null() {
        let buffer = string_from_bytes(b"".as_ptr(), 0, unsafe { crate::string_object::nat_rust_binary_encoding() }, ne)?;
        state_of(receiver).read_buffer = buffer.to_bits() as *mut c_void;
    }
    Ok(Value::from_bits(state_of(receiver).read_buffer as u64))
}

fn pending_is_empty(receiver: Value) -> bool {
    let state = state_of(receiver);
    state.read_buffer.is_null() || string_span(Value::from_bits(state.read_buffer as u64)).1 == 0
}

fn prepend_pending(receiver: Value, bytes: *const u8, length: usize, ne: *mut c_void) -> RubyResult<()> {
    let pending = pending_buffer(receiver, ne)?;
    let (old, old_length) = string_span(pending);
    let mut combined = Bytes::new();
    append_raw(&mut combined, bytes, length);
    append_raw(&mut combined, old, old_length);
    unsafe { set_string_bytes(pending, combined.data, combined.length) };
    Ok(())
}

// Up to `count` bytes, from the read-ahead buffer first.
fn read_bytes(env: *mut c_void, receiver: Value, count: usize, ne: *mut c_void) -> RubyResult<Bytes> {
    let mut output = Bytes::new();
    drain_pending(receiver, &mut output, count);
    if output.length < count {
        let wanted = count.wrapping_sub(output.length);
        if let Err(code) = read_once(env, receiver, &mut output, wanted, false, ne)? {
            read_failed(env, receiver, code, ne)?;
        }
    }
    Ok(output)
}

// The encoding of strings read from the stream. IO#external_encoding falls
// back to the default external encoding.
fn read_encoding(env: *mut c_void, receiver: Value, ne: *mut c_void) -> RubyResult<*mut c_void> {
    let encoding = send_with_arguments(env, receiver, c"external_encoding", &[], ne)?;
    if encoding.is_nil() {
        return Ok(crate::string_object::utf8_encoding());
    }
    Ok(encoding.to_bits() as *mut c_void)
}

fn find_bytes(haystack: &Bytes, pattern: *const u8, pattern_length: usize) -> Option<usize> {
    if pattern_length > haystack.length {
        return None;
    }
    let mut offset = 0;
    while offset <= haystack.length.wrapping_sub(pattern_length) {
        let mut matched: usize = 0;
        while matched < pattern_length
            && unsafe { haystack.data.wrapping_add(offset.wrapping_add(matched)).read() }
                == unsafe { pattern.wrapping_add(matched).read() }
        {
            matched = matched.wrapping_add(1);
        }
        if matched == pattern_length {
            return Some(offset);
        }
        offset = offset.wrapping_add(1);
    }
    None
}

fn valid_in_encoding(env: *mut c_void, line: &Bytes, encoding: *mut c_void, ne: *mut c_void) -> RubyResult<bool> {
    let candidate = string_from_bytes(line.data, line.length, encoding, ne)?;
    Ok(send_with_arguments(env, candidate, c"valid_encoding?", &[], ne)?.is_truthy())
}

// One line, as IO#gets reads it, without touching lineno, $., or $_.
fn read_line(
    env: *mut c_void, receiver: Value, separator: Value, limit: Option<i64>, chomp: bool, ne: *mut c_void,
) -> RubyResult<Value> {
    let encoding = read_encoding(env, receiver, ne)?;
    if separator.is_nil() {
        let contents = match limit {
            Some(limit) => read_bytes(env, receiver, limit.max(0) as usize, ne)?,
            None => {
                let mut output = Bytes::new();
                drain_pending(receiver, &mut output, usize::MAX);
                loop {
                    match read_once(env, receiver, &mut output, READ_CHUNK, false, ne)? {
                        Err(code) => return read_failed(env, receiver, code, ne),
                        Ok(0) => break,
                        Ok(_) => {}
                    }
                }
                output
            }
        };
        if contents.length == 0 && limit != Some(0) {
            return Ok(Value::NIL);
        }
        return string_from_bytes(contents.data, contents.length, encoding, ne);
    }

    if limit == Some(0) {
        return string_from_bytes(core::ptr::null(), 0, encoding, ne);
    }
    let (pattern, pattern_length) = string_span(separator);
    let chunk_size = limit.map_or(1024, |limit| limit.max(0) as usize);
    let mut line = Bytes::new();
    let mut found;
    loop {
        let pending = pending_buffer(receiver, ne)?;
        if byte_index(pending, separator, 0).is_some() {
            let (bytes, length) = string_span(pending);
            append_raw(&mut line, bytes, length);
            unsafe { set_string_bytes(pending, core::ptr::null(), 0) };
        } else {
            let chunk = read_bytes(env, receiver, chunk_size, ne)?;
            if chunk.length == 0 {
                if line.length == 0 {
                    return Ok(Value::NIL);
                }
                found = None;
                break;
            }
            append_raw(&mut line, chunk.data, chunk.length);
        }
        found = find_bytes(&line, pattern, pattern_length);
        if limit.is_some() || found.is_some() {
            break;
        }
    }

    // A limit that splits a character reads up to 16 more bytes to finish it.
    if limit.is_some() && found.is_none() {
        let mut extra: usize = 0;
        while extra < 16 && !valid_in_encoding(env, &line, encoding, ne)? {
            let byte = read_bytes(env, receiver, 1, ne)?;
            if byte.length == 0 {
                break;
            }
            append_raw(&mut line, byte.data, byte.length);
            extra = extra.wrapping_add(1);
        }
    }

    let mut length = line.length;
    if let Some(index) = found {
        let end = index.wrapping_add(pattern_length);
        prepend_pending(receiver, line.data.wrapping_add(end), line.length.wrapping_sub(end), ne)?;
        length = if chomp { index } else { end };
    }
    string_from_bytes(line.data, length, encoding, ne)
}

// gets and readline take (separator = $/, limit = nil), where a lone Integer
// is the limit and an empty separator means paragraphs.
fn line_arguments(env: *mut c_void, args: MethodArgs, ne: *mut c_void) -> RubyResult<(Value, Option<i64>)> {
    let mut separator = read_global(env, c"$/", ne)?;
    let mut limit = args.get(1);
    if args.len() > 0 {
        let value = args.get(0);
        if value.is_nil() {
            separator = Value::NIL;
        } else if value.as_fixnum().is_some() || crate::responds_to(env, value, c"to_int", ne)? {
            limit = value;
        } else {
            separator = coerce_value(env, value, ValueConversion::String, ne)?;
            if string_span(separator).1 == 0 {
                separator = crate::format_start(c"\n\n", ne)?;
            }
        }
    }
    let limit = if limit.is_nil() { None } else { Some(native_long(env, limit, ne)?) };
    Ok((separator, limit))
}

type Ne = *mut c_void;

unsafe fn io_fcntl(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    let command = native_int(env, args.get(0), ne)? as c_int;
    let value = args.get(1);
    let result = if value.is_nil() {
        unsafe { fcntl(fd, command) }
    } else if unsafe { crate::object::is_string(value) } {
        unsafe { fcntl(fd, command, crate::string_object::string_bytes_address(value.to_bits() as *mut c_void) as *const c_char) }
    } else {
        let number = native_int(env, value, ne)? as c_int;
        unsafe { fcntl(fd, command, number) }
    };
    if result < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_fixnum(result as i64))
}

unsafe fn io_fsync(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    if unsafe { fsync(fd) } < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_fixnum(0))
}

unsafe fn io_fdatasync(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let _fd = open_state(env, receiver, ne)?.fileno;
    #[cfg(not(target_os = "macos"))]
    if unsafe { fdatasync(_fd) } < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_fixnum(0))
}

unsafe fn io_close_on_exec(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    let flags = unsafe { fcntl(fd, F_GETFD) };
    if flags < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_bool(flags & FD_CLOEXEC != 0))
}

unsafe fn io_isatty(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    Ok(Value::from_bool(unsafe { isatty(fd) } == 1))
}

// In POSIX_FADV_* order on Linux.
const ADVICE: [&core::ffi::CStr; 6] = [c"normal", c"random", c"sequential", c"willneed", c"dontneed", c"noreuse"];

unsafe fn io_advise(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let _fd = open_state(env, receiver, ne)?.fileno;
    let advice = args.get(0);
    if !unsafe { crate::object::is_symbol(advice) } {
        return crate::value::conversion_error(env, advice, c"Symbol", crate::value::ConversionError::Implicit, ne);
    }
    let offset = if args.len() > 1 { native_long(env, args.get(1), ne)? } else { 0 };
    let length = if args.len() > 2 { native_long(env, args.get(2), ne)? } else { 0 };
    let mut index: usize = 0;
    while let Some(name) = ADVICE.get(index) {
        if intern_method_name(name, ne)?.to_bits() == advice.to_bits() {
            break;
        }
        index = index.wrapping_add(1);
    }
    if index >= ADVICE.len() {
        let inspected = send_with_arguments(env, advice, c"inspect", &[], ne)?;
        let message = crate::format_start(c"Unsupported advice: ", ne)?;
        send_with_arguments(env, message, c"<<", &[inspected], ne)?;
        let class = top_level_constant(env, c"NotImplementedError", ne)?;
        let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
        return unsafe { raise_prepared(env, exception.to_bits(), ne) };
    }
    #[cfg(not(target_os = "macos"))]
    {
        let result = unsafe { posix_fadvise(_fd, offset, length, index as c_int) };
        if result != 0 {
            return raise_errno(env, result, ne);
        }
    }
    let _ = (offset, length);
    Ok(Value::NIL)
}

unsafe fn io_pid(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    if state.pid == -1 {
        return Ok(Value::NIL);
    }
    check_open(env, state, ne)?;
    Ok(Value::from_fixnum(state.pid as i64))
}

unsafe fn io_lineno(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    Ok(Value::from_fixnum(reading_state(env, receiver, ne)?.lineno as i64))
}

unsafe fn io_set_lineno(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    reading_state(env, receiver, ne)?;
    let number = native_int(env, args.get(0), ne)?;
    state_of(receiver).lineno = number as c_int;
    Ok(args.get(0))
}

unsafe fn io_autoclose(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    Ok(Value::from_bool(open_state(env, receiver, ne)?.autoclose))
}

unsafe fn io_binmode_p(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let state = open_state(env, receiver, ne)?;
    Ok(Value::from_bool(state.external_encoding == unsafe { nat_rust_binary_encoding() }))
}

unsafe fn io_sync(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    Ok(Value::from_bool(open_state(env, receiver, ne)?.fmode & FMODE_SYNC != 0))
}

unsafe fn io_set_sync(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let state = open_state(env, receiver, ne)?;
    if args.get(0).is_truthy() {
        state.fmode |= FMODE_SYNC;
    } else {
        state.fmode &= !FMODE_SYNC;
    }
    Ok(args.get(0))
}

unsafe fn io_inspect(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    let class = send_with_arguments(env, receiver, c"class", &[], ne)?;
    let class_name = send_with_arguments(env, class, c"inspect", &[], ne)?;
    let output = crate::format_start(c"#<", ne)?;
    let append = |text: Value| send_with_arguments(env, output, c"<<", &[text], ne);
    append(class_name)?;
    append(crate::format_start(c":", ne)?)?;
    if !state.path.is_null() {
        append(Value::from_bits(state.path as u64))?;
        if state.closed {
            append(crate::format_start(c" (closed)", ne)?)?;
        }
    } else if state.closed {
        append(crate::format_start(c"(closed)", ne)?)?;
    } else {
        let mut text = Bytes::new();
        text.extend(b"fd ");
        push_decimal(&mut text, state.fileno as i64);
        append(binary_string(text.data, text.length, ne)?)?;
    }
    append(crate::format_start(c">", ne)?)?;
    Ok(output)
}

unsafe fn io_syswrite(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify, ne)?;
    let state = state_of(receiver);
    let result = single_write(state.fileno, string, true);
    if let Some(number) = result.as_fixnum().filter(|number| *number < 0) {
        return write_failed(env, receiver, number.wrapping_neg() as c_int, ne);
    }
    if state.fmode & FMODE_SYNC != 0 {
        unsafe { fsync(state.fileno) };
    }
    Ok(result)
}

// Keywords: exception.
unsafe fn io_write_nonblock(
    env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify, ne)?;
    let state = state_of(receiver);
    let flags = unsafe { fcntl(state.fileno, F_GETFL) };
    if flags >= 0 && flags & O_NONBLOCK == 0 {
        unsafe { fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK) };
    }
    let result = single_write(state.fileno, string, false);
    let Some(code) = result.as_fixnum().filter(|number| *number < 0).map(|number| number.wrapping_neg() as c_int) else {
        return Ok(result);
    };
    if code == EAGAIN {
        if !keywords.get(0).map_or(true, |value| value.is_truthy()) {
            return intern_method_name(c"wait_writable", ne);
        }
        return raise_named(env, c"EAGAINWaitWritable", &[], ne);
    }
    write_failed(env, receiver, code, ne)
}

unsafe fn io_pwrite(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    if unsafe { fcntl(fd, F_GETFL) } & O_ACCMODE == O_RDONLY {
        return integer_error(env, c"IOError", c"not opened for writing", ne);
    }
    let offset = native_long(env, args.get(1), ne)?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify, ne)?;
    let (bytes, length) = string_span(string);
    let result = unsafe { pwrite(state_of(receiver).fileno, bytes.cast(), length, offset) };
    if result < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_fixnum(result as i64))
}

// Keywords: chomp. Updates lineno, $., and $_.
unsafe fn io_gets(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let chomp = keywords.get(0).is_some_and(|value| value.is_truthy());
    let (separator, limit) = line_arguments(env, args, ne)?;
    let line = read_line(env, receiver, separator, limit, chomp, ne)?;
    if !line.is_nil() {
        let state = state_of(receiver);
        state.lineno = state.lineno.wrapping_add(1);
        crate::write_global(env, c"$.", Value::from_fixnum(state.lineno as i64), ne)?;
    }
    crate::write_global(env, c"$_", line, ne)?;
    Ok(line)
}

unsafe fn io_readline(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let line = unsafe { io_gets(env, receiver, args, keywords, block, ne) }?;
    if line.is_nil() {
        return end_of_file(env, ne);
    }
    Ok(line)
}

unsafe fn io_getc(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let separator = read_global(env, c"$/", ne)?;
    let line = read_line(env, receiver, separator, Some(1024), false, ne)?;
    if line.is_nil() {
        return Ok(line);
    }
    let character = send_with_arguments(env, line, c"chr", &[], ne)?;
    let (bytes, length) = string_span(line);
    let used = string_span(character).1;
    prepend_pending(receiver, bytes.wrapping_add(used), length.wrapping_sub(used), ne)?;
    Ok(character)
}

unsafe fn io_getbyte(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let byte = read_bytes(env, receiver, 1, ne)?;
    if byte.length == 0 {
        return Ok(Value::NIL);
    }
    Ok(Value::from_fixnum(unsafe { byte.data.read() } as i64))
}

unsafe fn io_readbyte(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let byte = unsafe { io_getbyte(env, receiver, args, keywords, block, ne) }?;
    if byte.is_nil() {
        return end_of_file(env, ne);
    }
    Ok(byte)
}

unsafe fn io_each_byte(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if block.is_null() {
        let name = intern_method_name(c"each_byte", ne)?;
        return send_with_arguments(env, receiver, c"enum_for", &[name], ne);
    }
    let mut runner = unsafe { crate::Block::new(env, block, ne) };
    loop {
        let byte = unsafe { io_getbyte(env, receiver, args, keywords, core::ptr::null_mut(), ne) }?;
        if byte.is_nil() {
            return Ok(receiver);
        }
        runner.run(&[byte])?;
    }
}

fn unget_bytes(env: *mut c_void, receiver: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    reading_state(env, receiver, ne)?;
    if value.is_nil() {
        return Ok(Value::NIL);
    }
    if unsafe { crate::object::is_integer(value) } {
        let byte = match value.as_fixnum() {
            Some(number) if number <= 0xff => (number & 0xff) as u8,
            _ => 0xff,
        };
        prepend_pending(receiver, &byte, 1, ne)?;
    } else {
        let string = coerce_value(env, value, ValueConversion::String, ne)?;
        let (bytes, length) = string_span(string);
        prepend_pending(receiver, bytes, length, ne)?;
    }
    Ok(Value::NIL)
}

unsafe fn io_ungetbyte(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    unget_bytes(env, receiver, args.get(0), ne)
}

// An Integer is a codepoint in the external encoding.
unsafe fn io_ungetc(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let value = args.get(0);
    if !unsafe { crate::object::is_integer(value) } {
        let string = coerce_value(env, value, ValueConversion::String, ne)?;
        return unget_bytes(env, receiver, string, ne);
    }
    reading_state(env, receiver, ne)?;
    let encoding = state_of(receiver).external_encoding;
    let encoding = if encoding.is_null() {
        let class = top_level_constant(env, c"Encoding", ne)?;
        send_with_arguments(env, class, c"default_external", &[], ne)?
    } else {
        Value::from_bits(encoding as u64)
    };
    let character = send_with_arguments(env, value, c"chr", &[encoding], ne)?;
    let (bytes, length) = string_span(character);
    prepend_pending(receiver, bytes, length, ne)?;
    Ok(Value::NIL)
}

unsafe fn io_eof(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = reading_state(env, receiver, ne)?.fileno;
    if !pending_is_empty(receiver) {
        return Ok(Value::from_bool(false));
    }
    let mut available: c_int = 0;
    if unsafe { ioctl(fd, FIONREAD, &mut available as *mut c_int) } < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_bool(available == 0))
}

unsafe fn io_sysread(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let count = read_length(env, args.get(0), ne)?;
    let buffer = args.get(1);
    if count == 0 && !buffer.is_nil() {
        return Ok(buffer);
    }
    if !pending_is_empty(receiver) {
        return integer_error(env, c"IOError", c"sysread for buffered IO", ne);
    }
    let result = unsafe { read_io(env, receiver, args, ne) }?;
    if result.is_nil() {
        return end_of_file(env, ne);
    }
    Ok(result)
}

unsafe fn io_pread(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    reading_state(env, receiver, ne)?;
    let count = native_long(env, args.get(0), ne)?;
    if count < 0 {
        let message = b"negative string size (or size too big)";
        let mut detail = 0;
        let status = unsafe { pack_argument_error_status(env, message.as_ptr().cast(), message.len(), ne, &mut detail) };
        return crate::read_value_outcome(status, detail);
    }
    let buffer = args.get(2);
    if count == 0 && !buffer.is_nil() {
        return Ok(buffer);
    }
    let offset = native_long(env, args.get(1), ne)?;
    let buffer = if buffer.is_nil() { buffer } else { coerce_value(env, buffer, ValueConversion::String, ne)? };
    let mut output = Bytes::new();
    let mut index: usize = 0;
    while index < count as usize {
        output.push(0);
        index = index.wrapping_add(1);
    }
    let result = unsafe { pread(state_of(receiver).fileno, output.data.cast(), count as usize, offset) };
    if result < 0 {
        return raise_errno(env, errno(), ne);
    }
    if result == 0 && count != 0 {
        return end_of_file(env, ne);
    }
    if buffer.is_nil() {
        return string_from_bytes(output.data, result as usize, crate::string_object::utf8_encoding(), ne);
    }
    unsafe { set_string_bytes(buffer, output.data, result as usize) };
    Ok(buffer)
}

// print, puts, putc, and << call `write` dynamically, as MRI does.
fn dynamic_write(env: *mut c_void, receiver: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    send_with_arguments(env, receiver, c"write", &[value], ne)
}

unsafe fn io_append(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    dynamic_write(env, receiver, args.get(0), ne)?;
    Ok(receiver)
}

unsafe fn io_print(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if args.len() == 0 {
        let line = read_global(env, c"$_", ne)?;
        dynamic_write(env, receiver, line, ne)?;
    } else {
        let separator = read_global(env, c"$,", ne)?;
        let mut index = 0;
        while index < args.len() {
            if index > 0 && !separator.is_nil() {
                dynamic_write(env, receiver, separator, ne)?;
            }
            dynamic_write(env, receiver, args.get(index), ne)?;
            index = index.wrapping_add(1);
        }
    }
    let record = read_global(env, c"$\\", ne)?;
    if !record.is_nil() {
        dynamic_write(env, receiver, record, ne)?;
    }
    Ok(Value::NIL)
}

// A String writes its first character; anything else writes its low byte.
unsafe fn io_putc(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let value = args.get(0);
    let character = if unsafe { crate::object::is_string(value) } {
        send_with_arguments(env, value, c"[]", &[Value::from_fixnum(0)], ne)?
    } else {
        let code = native_long(env, value, ne)?;
        send_with_arguments(env, Value::from_fixnum(code & 0xff), c"chr", &[], ne)?
    };
    dynamic_write(env, receiver, character, ne)?;
    Ok(value)
}

fn puts_string(env: *mut c_void, receiver: Value, string: Value, ne: Ne) -> RubyResult<()> {
    dynamic_write(env, receiver, string, ne)?;
    let (bytes, length) = string_span(string);
    if length == 0 || unsafe { bytes.wrapping_add(length.wrapping_sub(1)).read() } != b'\n' {
        dynamic_write(env, receiver, crate::format_start(c"\n", ne)?, ne)?;
    }
    Ok(())
}

// `seen` holds the arrays being printed, so a recursive one prints [...].
fn puts_object(env: *mut c_void, receiver: Value, object: Value, seen: &mut Bytes, ne: Ne) -> RubyResult<()> {
    if unsafe { crate::object::is_string(object) } {
        return puts_string(env, receiver, object, ne);
    }
    if unsafe { crate::object::is_array(object) } || crate::responds_to(env, object, c"to_ary", ne)? {
        let array = coerce_value(env, object, ValueConversion::Array, ne)?;
        let bits = array.to_bits().to_le_bytes();
        let mut offset = 0;
        while offset < seen.length {
            let mut matches = true;
            let mut index: usize = 0;
            while index < 8 {
                let byte = unsafe { seen.data.wrapping_add(offset.wrapping_add(index)).read() };
                if Some(&byte) != bits.get(index) {
                    matches = false;
                }
                index = index.wrapping_add(1);
            }
            if matches {
                return puts_string(env, receiver, crate::format_start(c"[...]", ne)?, ne);
            }
            offset = offset.wrapping_add(8);
        }
        let mark = seen.length;
        let mut index: usize = 0;
        while let Some(&byte) = bits.get(index) {
            seen.push(byte);
            index = index.wrapping_add(1);
        }
        let mut item = 0;
        while let Some(value) = crate::array_object::ArrayHandle::from_value(array).and_then(|handle| handle.get(item)) {
            puts_object(env, receiver, value, seen, ne)?;
            item = item.wrapping_add(1);
        }
        seen.truncate(mark);
        return Ok(());
    }
    let string = send_with_arguments(env, object, c"to_s", &[], ne)?;
    if unsafe { crate::object::is_string(string) } {
        return puts_string(env, receiver, string, ne);
    }
    let kernel = top_level_constant(env, c"Kernel", ne)?;
    let name = intern_method_name(c"to_s", ne)?;
    let method = send_with_arguments(env, kernel, c"instance_method", &[name], ne)?;
    let string = send_with_arguments(env, method, c"bind_call", &[object], ne)?;
    puts_string(env, receiver, string, ne)
}

unsafe fn io_puts(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if args.len() == 0 {
        dynamic_write(env, receiver, crate::format_start(c"\n", ne)?, ne)?;
        return Ok(Value::NIL);
    }
    let mut seen = Bytes::new();
    let mut index = 0;
    while index < args.len() {
        puts_object(env, receiver, args.get(index), &mut seen, ne)?;
        index = index.wrapping_add(1);
    }
    Ok(Value::NIL)
}

rust_method!(nat_rust_io_fcntl, io_fcntl);
rust_method!(nat_rust_io_fsync, io_fsync);
rust_method!(nat_rust_io_fdatasync, io_fdatasync);
rust_method!(nat_rust_io_close_on_exec, io_close_on_exec);
rust_method!(nat_rust_io_isatty, io_isatty);
rust_method!(nat_rust_io_advise, io_advise);
rust_method!(nat_rust_io_pid, io_pid);
rust_method!(nat_rust_io_lineno, io_lineno);
rust_method!(nat_rust_io_set_lineno, io_set_lineno);
rust_method!(nat_rust_io_autoclose, io_autoclose);
rust_method!(nat_rust_io_binmode_p, io_binmode_p);
rust_method!(nat_rust_io_sync, io_sync);
rust_method!(nat_rust_io_set_sync, io_set_sync);
rust_method!(nat_rust_io_inspect, io_inspect);
rust_method!(nat_rust_io_syswrite, io_syswrite);
rust_method!(nat_rust_io_write_nonblock, io_write_nonblock);
rust_method!(nat_rust_io_pwrite, io_pwrite);
rust_method!(nat_rust_io_gets, io_gets);
rust_method!(nat_rust_io_readline, io_readline);
rust_method!(nat_rust_io_getc, io_getc);
rust_method!(nat_rust_io_getbyte, io_getbyte);
rust_method!(nat_rust_io_readbyte, io_readbyte);
rust_method!(nat_rust_io_each_byte, io_each_byte);
rust_method!(nat_rust_io_ungetbyte, io_ungetbyte);
rust_method!(nat_rust_io_ungetc, io_ungetc);
rust_method!(nat_rust_io_eof, io_eof);
rust_method!(nat_rust_io_sysread, io_sysread);
rust_method!(nat_rust_io_pread, io_pread);
rust_method!(nat_rust_io_append, io_append);
rust_method!(nat_rust_io_print, io_print);
rust_method!(nat_rust_io_putc, io_putc);
rust_method!(nat_rust_io_puts, io_puts);

const SEEK_SET: c_int = 0;
const SEEK_CUR: c_int = 1;
const SEEK_END: c_int = 2;

fn clear_pending(receiver: Value) {
    let state = state_of(receiver);
    if !state.read_buffer.is_null() {
        unsafe { set_string_bytes(Value::from_bits(state.read_buffer as u64), core::ptr::null(), 0) };
    }
}

fn pending_length(receiver: Value) -> i64 {
    let state = state_of(receiver);
    if state.read_buffer.is_null() {
        return 0;
    }
    string_span(Value::from_bits(state.read_buffer as u64)).1 as i64
}

// An Integer, or :SET, :CUR, or :END.
fn whence_argument(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<c_int> {
    if let Some(number) = value.as_fixnum() {
        return Ok(number as c_int);
    }
    if unsafe { crate::object::is_symbol(value) } {
        let names = [(c"SET", SEEK_SET), (c"CUR", SEEK_CUR), (c"END", SEEK_END)];
        let mut index: usize = 0;
        while let Some(&(name, whence)) = names.get(index) {
            if intern_method_name(name, ne)?.to_bits() == value.to_bits() {
                return Ok(whence);
            }
            index = index.wrapping_add(1);
        }
        return integer_error(env, c"TypeError", c"no implicit conversion of Symbol into Integer", ne);
    }
    crate::value::conversion_error(env, value, c"Integer", crate::value::ConversionError::Implicit, ne)?;
    Ok(SEEK_SET)
}

fn seek_to(env: *mut c_void, receiver: Value, amount: Value, whence: Option<Value>, ne: Ne) -> RubyResult<i64> {
    open_state(env, receiver, ne)?;
    let mut amount = native_long(env, amount, ne)?;
    let whence = match whence {
        Some(value) => whence_argument(env, value, ne)?,
        None => SEEK_SET,
    };
    if whence == SEEK_CUR {
        amount = amount.wrapping_sub(pending_length(receiver));
    }
    let result = unsafe { lseek(state_of(receiver).fileno, amount, whence) };
    if result < 0 {
        raise_errno(env, errno(), ne)?;
    }
    clear_pending(receiver);
    Ok(result)
}

fn current_position(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<i64> {
    let fd = open_state(env, receiver, ne)?.fileno;
    let result = unsafe { lseek(fd, 0, SEEK_CUR) };
    if result < 0 {
        raise_errno(env, errno(), ne)?;
    }
    Ok(result.wrapping_sub(pending_length(receiver)))
}

unsafe fn io_seek(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let whence = if args.len() > 1 { Some(args.get(1)) } else { None };
    seek_to(env, receiver, args.get(0), whence, ne)?;
    Ok(Value::from_fixnum(0))
}

unsafe fn io_sysseek(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if !pending_is_empty(receiver) {
        return integer_error(env, c"IOError", c"sysseek for buffered IO", ne);
    }
    let whence = if args.len() > 1 { Some(args.get(1)) } else { None };
    seek_to(env, receiver, args.get(0), whence, ne)?;
    Ok(Value::from_fixnum(current_position(env, receiver, ne)?))
}

unsafe fn io_tell(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    Ok(Value::from_fixnum(current_position(env, receiver, ne)?))
}

unsafe fn io_set_pos(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    Ok(Value::from_fixnum(seek_to(env, receiver, args.get(0), None, ne)?))
}

unsafe fn io_rewind(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    seek_to(env, receiver, Value::from_fixnum(0), None, ne)?;
    state_of(receiver).lineno = 0;
    Ok(Value::from_fixnum(0))
}

unsafe fn io_stat(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    crate::file_object::descriptor_stat(env, fd, ne)
}

rust_method!(nat_rust_io_seek, io_seek);
rust_method!(nat_rust_io_sysseek, io_sysseek);
rust_method!(nat_rust_io_tell, io_tell);
rust_method!(nat_rust_io_set_pos, io_set_pos);
rust_method!(nat_rust_io_rewind, io_rewind);
rust_method!(nat_rust_io_stat, io_stat);

const F_SETFD: c_int = 2;
const STDERR_FILENO: c_int = 2;

fn close_io(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    if state.closed || !state.autoclose {
        return Ok(Value::NIL);
    }
    state.closed = true;
    if state.fileno >= 0 && state.fileno <= STDERR_FILENO {
        return Ok(Value::NIL);
    }
    // A thread blocked reading this descriptor must not keep using it.
    unsafe { nat_rust_thread_wake_all() };
    let result = if !state.fileptr.is_null() && state.pid > 0 {
        let mut detail = 0;
        let mut result: c_int = 0;
        let status = unsafe { nat_rust_io_close_process(env, state.fileptr, state.pid, &mut result, ne, &mut detail) };
        crate::read_outcome(status, detail)?;
        result
    } else {
        unsafe { close(state.fileno) }
    };
    if result == -1 {
        raise_errno(env, errno(), ne)?;
    }
    state_of(receiver).fileno = -1;
    Ok(Value::NIL)
}

fn set_binmode(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = open_state(env, receiver, ne)?;
    state.external_encoding = unsafe { nat_rust_binary_encoding() };
    state.internal_encoding = core::ptr::null_mut();
    Ok(receiver)
}

fn set_close_on_exec(env: *mut c_void, receiver: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    let flags = unsafe { fcntl(fd, F_GETFD) };
    if flags < 0 {
        raise_errno(env, errno(), ne)?;
    }
    let wanted = if value.is_truthy() { flags | FD_CLOEXEC } else { flags & !FD_CLOEXEC };
    if unsafe { fcntl(fd, F_SETFD, wanted) } < 0 {
        raise_errno(env, errno(), ne)?;
    }
    Ok(value)
}

fn set_autoclose(env: *mut c_void, receiver: Value, value: Value, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?.autoclose = value.is_truthy();
    Ok(value)
}

fn set_nonblock(env: *mut c_void, receiver: Value, enable: bool, ne: Ne) -> RubyResult<Value> {
    let fd = state_of(receiver).fileno;
    let flags = unsafe { fcntl(fd, F_GETFL) };
    if flags < 0 {
        raise_errno(env, errno(), ne)?;
    }
    let wanted = if enable { flags | O_NONBLOCK } else { flags & !O_NONBLOCK };
    if wanted != flags && unsafe { fcntl(fd, F_SETFL, wanted) } < 0 {
        raise_errno(env, errno(), ne)?;
    }
    Ok(Value::NIL)
}

// The IO itself, the result of a to_io conversion, or nil.
fn try_convert(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<Value> {
    if unsafe { crate::object::is_io(value) } {
        return Ok(value);
    }
    if !crate::responds_to(env, value, c"to_io", ne)? {
        return Ok(Value::NIL);
    }
    let io = send_with_arguments(env, value, c"to_io", &[], ne)?;
    if unsafe { crate::object::is_io(io) } {
        return Ok(io);
    }
    crate::value::conversion_error(env, value, c"IO", crate::value::ConversionError::BadResult(c"to_io", io), ne)
}

rust_method!(nat_rust_io_close, |env, receiver, _, _, _, ne| close_io(env, receiver, ne));
rust_method!(nat_rust_io_closed, |_, receiver, _, _, _, _| Ok(Value::from_bool(state_of(receiver).closed)));
rust_method!(nat_rust_io_fileno, |env, receiver, _, _, _, ne| Ok(Value::from_fixnum(open_state(env, receiver, ne)?.fileno as i64)));
rust_method!(nat_rust_io_to_io, |_, receiver, _, _, _, _| Ok(receiver));
rust_method!(nat_rust_io_path, |env, receiver, _, _, _, ne| {
    let path = state_of(receiver).path;
    if path.is_null() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, Value::from_bits(path as u64), c"dup", &[], ne)
});
rust_method!(nat_rust_io_binmode, |env, receiver, _, _, _, ne| set_binmode(env, receiver, ne));
rust_method!(nat_rust_io_set_close_on_exec, |env, receiver, args, _, _, ne| set_close_on_exec(env, receiver, args.get(0), ne));
rust_method!(nat_rust_io_set_autoclose, |env, receiver, args, _, _, ne| set_autoclose(env, receiver, args.get(0), ne));
rust_method!(nat_rust_io_try_convert, |env, _, args, _, _, ne| try_convert(env, args.get(0), ne));

// Entry points for C++ code that still calls these IoObject operations.
macro_rules! io_operation {
    ($export:ident, |$env:ident, $receiver:ident, $value:ident, $ne:ident| $body:expr) => {
        /// # Safety
        ///
        /// The environment and IO are live. Both outcome slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export(
            $env: *mut c_void, $receiver: Value, $value: Value, $ne: *mut c_void, payload: *mut u64,
        ) -> Status {
            unsafe { crate::write_value_outcome($body, payload) }
        }
    };
}

io_operation!(nat_rust_io_close_operation, |env, receiver, _value, ne| close_io(env, receiver, ne));
io_operation!(nat_rust_io_binmode_operation, |env, receiver, _value, ne| set_binmode(env, receiver, ne));
io_operation!(nat_rust_io_close_on_exec_operation, |env, receiver, value, ne| set_close_on_exec(env, receiver, value, ne));
io_operation!(nat_rust_io_autoclose_operation, |env, receiver, value, ne| set_autoclose(env, receiver, value, ne));
io_operation!(nat_rust_io_nonblock_operation, |env, receiver, value, ne| set_nonblock(env, receiver, value.is_truthy(), ne));
io_operation!(nat_rust_io_try_convert_operation, |env, _receiver, value, ne| try_convert(env, value, ne));

const FMODE_WRITABLE: c_int = 0x2;

fn encoding_class(env: *mut c_void, ne: Ne) -> RubyResult<Value> {
    top_level_constant(env, c"Encoding", ne)
}

fn encoding_value(encoding: *mut c_void) -> Value {
    if encoding.is_null() { Value::NIL } else { Value::from_bits(encoding as u64) }
}

fn find_encoding(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<*mut c_void> {
    if unsafe { crate::object::is_encoding(value) } {
        return Ok(value.to_bits() as *mut c_void);
    }
    let name = coerce_value(env, value, ValueConversion::String, ne)?;
    let encoding = send_with_arguments(env, encoding_class(env, ne)?, c"find", &[name], ne)?;
    Ok(encoding.to_bits() as *mut c_void)
}

// IO#set_encoding(external, internal). Passing nil alone resets to the
// default encodings, and "ext:int" names both.
pub(crate) fn set_encoding(
    env: *mut c_void, receiver: Value, external: Option<Value>, internal: Option<Value>, ne: Ne,
) -> RubyResult<Value> {
    let mut external_value = external.unwrap_or(Value::NIL);
    let mut internal_value = internal.unwrap_or(Value::NIL);
    if external.is_some() && external_value.is_nil() && internal_value.is_nil() {
        let class = encoding_class(env, ne)?;
        let default_internal = send_with_arguments(env, class, c"default_internal", &[], ne)?;
        let default_external = send_with_arguments(env, class, c"default_external", &[], ne)?;
        let binary = unsafe { nat_rust_binary_encoding() };
        let state = state_of(receiver);
        if !default_internal.is_nil() && default_external.to_bits() as *mut c_void != binary {
            state.external_encoding = default_external.to_bits() as *mut c_void;
            state.internal_encoding = default_internal.to_bits() as *mut c_void;
            if state.external_encoding == state.internal_encoding {
                state.internal_encoding = core::ptr::null_mut();
            }
        } else {
            state.external_encoding = core::ptr::null_mut();
            state.internal_encoding = core::ptr::null_mut();
        }
        return Ok(receiver);
    }
    if internal_value.is_nil()
        && external.is_some()
        && (unsafe { crate::object::is_string(external_value) } || crate::responds_to(env, external_value, c"to_str", ne)?)
    {
        external_value = coerce_value(env, external_value, ValueConversion::String, ne)?;
        let colon = crate::format_start(c":", ne)?;
        if send_with_arguments(env, external_value, c"include?", &[colon], ne)?.is_truthy() {
            let parts = send_with_arguments(env, external_value, c"split", &[colon], ne)?;
            external_value = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(0)], ne)?;
            internal_value = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(1)], ne)?;
        }
    }
    let new_external = if external_value.is_nil() { core::ptr::null_mut() } else { find_encoding(env, external_value, ne)? };
    let mut new_internal = if internal_value.is_nil() { core::ptr::null_mut() } else { find_encoding(env, internal_value, ne)? };
    if !new_external.is_null() && new_external == new_internal {
        new_internal = core::ptr::null_mut();
    }
    let state = state_of(receiver);
    if !new_external.is_null() {
        state.external_encoding = new_external;
    }
    if !new_internal.is_null() {
        state.internal_encoding = new_internal;
    }
    Ok(receiver)
}

// Writable streams and streams with an internal encoding report only an
// explicit external encoding; others fall back to Encoding.default_external.
fn external_encoding(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    if !state.internal_encoding.is_null() || state.fmode & FMODE_WRITABLE != 0 || !state.external_encoding.is_null() {
        return Ok(encoding_value(state.external_encoding));
    }
    send_with_arguments(env, encoding_class(env, ne)?, c"default_external", &[], ne)
}

rust_method!(nat_rust_io_external_encoding, |env, receiver, _, _, _, ne| external_encoding(env, receiver, ne));
rust_method!(nat_rust_io_internal_encoding, |_, receiver, _, _, _, _| Ok(encoding_value(state_of(receiver).internal_encoding)));
rust_method!(nat_rust_io_set_encoding, |env, receiver, args, _, _, ne| {
    let internal = if args.len() > 1 { Some(args.get(1)) } else { None };
    set_encoding(env, receiver, Some(args.get(0)), internal, ne)
});

/// # Safety
///
/// The environment and IO are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_set_encoding_operation(
    env: *mut c_void, receiver: Value, external: Value, internal: Value, has_external: bool, has_internal: bool,
    ne: *mut c_void, payload: *mut u64,
) -> Status {
    let external = if has_external { Some(external) } else { None };
    let internal = if has_internal { Some(internal) } else { None };
    unsafe { crate::write_value_outcome(set_encoding(env, receiver, external, internal, ne), payload) }
}

/// # Safety
///
/// The environment and IO are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_external_encoding_operation(
    env: *mut c_void, receiver: Value, ne: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(external_encoding(env, receiver, ne), payload) }
}

const FD_CLOEXEC_FLAG: c_int = FD_CLOEXEC;
const EINVAL: c_int = 22;

fn readable_flags(flags: c_int) -> bool {
    flags & O_ACCMODE != O_WRONLY
}

fn writable_flags(flags: c_int) -> bool {
    flags & O_ACCMODE != O_RDONLY
}

fn fmode_from_flags(flags: c_int) -> c_int {
    let mut fmode = 0;
    if readable_flags(flags) {
        fmode |= FMODE_READABLE;
    }
    if writable_flags(flags) {
        fmode |= FMODE_WRITABLE;
    }
    fmode
}

fn warn_message(env: *mut c_void, message: Value, ne: Ne) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_env_warn_message(env, message, ne, &mut detail) };
    crate::read_outcome(status, detail).map(|_| ())
}

// IO.new(fd, mode = nil, **options).
unsafe fn io_initialize(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let mut options = crate::ioutil::empty_options();
    let kwargs = keywords.get(0).unwrap_or(Value::NIL);
    crate::ioutil::parse_open_options(env, args.get(1), kwargs, &mut options, ne)?;
    let fd = native_int(env, args.get(0), ne)? as c_int;
    let actual = unsafe { fcntl(fd, F_GETFL) };
    if actual < 0 {
        return raise_errno(env, errno(), ne);
    }
    if options.has_mode
        && ((readable_flags(options.flags) && !readable_flags(actual)) || (writable_flags(options.flags) && !writable_flags(actual)))
    {
        return raise_errno(env, EINVAL, ne);
    }
    let state = state_of(receiver);
    state.fileno = fd;
    state.fmode = fmode_from_flags(if options.has_mode { options.flags } else { actual });
    let (external, internal) = (encoding_value(options.external_encoding), encoding_value(options.internal_encoding));
    set_encoding(env, receiver, Some(external), Some(internal), ne)?;
    let state = state_of(receiver);
    state.autoclose = options.autoclose;
    state.path = options.path;
    if !block.is_null() {
        let class = send_with_arguments(env, receiver, c"class", &[], ne)?;
        let name = send_with_arguments(env, class, c"inspect", &[], ne)?;
        let message = send_with_arguments(env, name, c"+", &[crate::format_start(c"::new() does not take block; use ", ne)?], ne)?;
        send_with_arguments(env, message, c"<<", &[name], ne)?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c"::open() instead", ne)?], ne)?;
        warn_message(env, message, ne)?;
    }
    Ok(Value::NIL)
}

unsafe fn io_dup(env: *mut c_void, receiver: Value, _: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let fd = open_state(env, receiver, ne)?.fileno;
    let copy = unsafe { dup(fd) };
    if copy < 0 {
        return raise_errno(env, errno(), ne);
    }
    let class = send_with_arguments(env, receiver, c"class", &[], ne)?;
    let io = send_with_arguments(env, class, c"new", &[Value::from_fixnum(copy as i64)], ne)?;
    set_close_on_exec(env, io, Value::from_bool(true), ne)?;
    set_autoclose(env, io, Value::from_bool(true), ne)?;
    Ok(io)
}

// Runs the block with `value`, then closes each IO even if the block exits.
fn yield_then_close(env: *mut c_void, block: *mut c_void, value: Value, ios: &[Value], ne: Ne) -> RubyResult<Value> {
    let result = unsafe { crate::Block::new(env, block, ne) }.run(&[value]);
    let mut index: usize = 0;
    while let Some(&io) = ios.get(index) {
        let closed = send_with_arguments(env, io, c"close", &[], ne);
        if result.is_ok() {
            closed?;
        }
        index = index.wrapping_add(1);
    }
    result
}

fn new_without_new(env: *mut c_void, class: Value, fd: c_int, ne: Ne) -> RubyResult<Value> {
    let io = send_with_arguments(env, class, c"allocate", &[], ne)?;
    let initialize = intern_method_name(c"initialize", ne)?;
    send_with_arguments(env, io, c"__send__", &[initialize, Value::from_fixnum(fd as i64)], ne)?;
    Ok(io)
}

// IO.pipe(external = nil, internal = nil). Both ends are close-on-exec and
// nonblocking; blocking reads wait in select_read.
unsafe fn io_pipe(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let mut descriptors = [0 as c_int; 2];
    if unsafe { pipe(descriptors.as_mut_ptr()) } < 0 {
        return raise_errno(env, errno(), ne);
    }
    let mut index: usize = 0;
    while let Some(&fd) = descriptors.get(index) {
        unsafe {
            fcntl(fd, F_SETFD, FD_CLOEXEC_FLAG);
            fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
        }
        index = index.wrapping_add(1);
    }
    // MRI doesn't go through IO.new, so an overridden `new` isn't called.
    let read_end = new_without_new(env, receiver, descriptors[0], ne)?;
    let write_end = new_without_new(env, receiver, descriptors[1], ne)?;
    let external = if args.len() > 0 { Some(args.get(0)) } else { None };
    let internal = if args.len() > 1 { Some(args.get(1)) } else { None };
    if external.is_some() {
        set_encoding(env, read_end, external, internal, ne)?;
    }
    let pipes = crate::array_object::array_pair(read_end, write_end, ne)?;
    if block.is_null() {
        return Ok(pipes);
    }
    yield_then_close(env, block, pipes, &[read_end, write_end], ne)
}

// IO.popen(command, mode = "r"), without the env, keyword, or fork forms.
unsafe fn io_popen(env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, block: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if keywords.get(0).is_some() {
        return integer_error(env, c"NotImplementedError", c"IO.popen with keyword arguments is not yet supported", ne);
    }
    if args.len() > 2 {
        return integer_error(env, c"NotImplementedError", c"IO.popen with env is not yet supported", ne);
    }
    let command = coerce_value(env, args.get(0), ValueConversion::String, ne)?;
    let (bytes, length) = string_span(command);
    if length > 0 && unsafe { bytes.read() } == b'-' {
        return integer_error(env, c"NotImplementedError", c"IO.popen with \"-\" to fork is not yet supported", ne);
    }
    let mode = if args.len() > 1 { coerce_value(env, args.get(1), ValueConversion::String, ne)? } else { crate::format_start(c"r", ne)? };
    let (mut fd, mut pid): (c_int, c_int) = (-1, -1);
    let mut fileptr: *mut c_void = core::ptr::null_mut();
    let mut detail = 0;
    let status = unsafe { nat_rust_io_open_process(env, command, mode, &mut fd, &mut pid, &mut fileptr, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    let io = send_with_arguments(env, receiver, c"new", &[Value::from_fixnum(fd as i64)], ne)?;
    let state = state_of(io);
    state.fileptr = fileptr;
    state.pid = pid;
    if block.is_null() {
        return Ok(io);
    }
    yield_then_close(env, block, io, &[io], ne)
}

rust_method!(nat_rust_io_initialize, io_initialize);
rust_method!(nat_rust_io_dup, io_dup);
rust_method!(nat_rust_io_pipe, io_pipe);
rust_method!(nat_rust_io_popen, io_popen);

// IO#nonblock? and IO#nonblock= from lib/io/nonblock.rb.
rust_call!(nat_rust_io_nonblock_p, |env, receiver, _, ne| {
    let fd = open_state(env, receiver, ne)?.fileno;
    let flags = unsafe { fcntl(fd, F_GETFL) };
    if flags < 0 {
        return raise_errno(env, errno(), ne);
    }
    Ok(Value::from_bool(flags & O_NONBLOCK != 0))
});
rust_call!(nat_rust_io_set_nonblock, |env, receiver, args, ne| {
    open_state(env, receiver, ne)?;
    set_nonblock(env, receiver, args.get(0).is_truthy(), ne)?;
    Ok(args.get(0))
});

// select(2)'s fd_set: on little-endian macOS and Linux, descriptor n is bit
// n % 8 of byte n / 8 in a 1024-bit set.
#[repr(C)]
struct FdSet {
    bytes: [u8; 128],
}

impl FdSet {
    fn new() -> Self {
        Self { bytes: [0; 128] }
    }

    fn insert(&mut self, fd: c_int) {
        if let Some(byte) = self.bytes.get_mut((fd as usize) >> 3) {
            *byte |= 1u8.rotate_left((fd as u32) & 7);
        }
    }

    fn contains(&self, fd: c_int) -> bool {
        self.bytes.get((fd as usize) >> 3).is_some_and(|byte| byte & 1u8.rotate_left((fd as u32) & 7) != 0)
    }
}

#[repr(C)]
struct Timeout {
    seconds: i64,
    microseconds: core::ffi::c_long,
}

const EBADF: c_int = 9;

// Marks the current thread as sleeping until dropped.
struct Sleeping;

impl Sleeping {
    fn start() -> Self {
        unsafe { nat_rust_thread_set_sleeping(true) };
        Self
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        unsafe { nat_rust_thread_set_sleeping(false) };
    }
}

// Clears the wake pipe and runs this thread's pending :on_blocking
// interrupts, which can raise or kill it.
fn deliver_interrupts(env: *mut c_void, ne: Ne) -> RubyResult<()> {
    unsafe { nat_rust_thread_clear_wake_pipe() };
    let mut detail = 0;
    let status = unsafe { nat_rust_thread_deliver_blocking(env, ne, &mut detail) };
    crate::read_outcome(status, detail).map(|_| ())
}

// Waits until the descriptor is readable. The thread wake pipe stays in the
// set so another thread can interrupt the wait.
fn select_read(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<()> {
    let wake = unsafe { nat_rust_thread_wake_pipe() };
    loop {
        let state = state_of(receiver);
        if state.closed {
            return integer_error(env, c"IOError", c"closed stream", ne);
        }
        let fd = state.fileno;
        let mut read_set = FdSet::new();
        read_set.insert(fd);
        read_set.insert(wake);
        let count = fd.max(wake).wrapping_add(1);
        let result =
            unsafe { select(count, &mut read_set, core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut()) };
        if result == -1 {
            let code = errno();
            if code == EINTR {
                continue;
            }
            // macOS reports EBADF when the descriptor is closed while selecting.
            if code == EBADF && state_of(receiver).closed {
                return integer_error(env, c"IOError", c"closed stream", ne);
            }
            return raise_errno(env, code, ne).map(|_| ());
        }
        if read_set.contains(wake) {
            deliver_interrupts(env, ne)?;
            if state_of(receiver).closed {
                return integer_error(env, c"IOError", c"closed stream", ne);
            }
        }
        if read_set.contains(fd) {
            return Ok(());
        }
    }
}

// Restores a descriptor's blocking mode when dropped.
struct RestoreFlags {
    fd: c_int,
    flags: c_int,
}

impl Drop for RestoreFlags {
    fn drop(&mut self) {
        unsafe { fcntl(self.fd, F_SETFL, self.flags) };
    }
}

// Reads without blocking the whole process: the descriptor is made
// nonblocking and the thread waits in select_read, where thread interrupts
// still arrive. A plain select-then-read would hang on a listening socket
// that never becomes readable, hiding the ENOTCONN read reports at once.
fn blocking_read(env: *mut c_void, receiver: Value, buffer: *mut u8, count: usize, ne: Ne) -> RubyResult<Result<usize, c_int>> {
    let _sleeping = Sleeping::start();
    let fd = state_of(receiver).fileno;
    let flags = unsafe { fcntl(fd, F_GETFL) };
    let _restore = if flags != -1 && flags & O_NONBLOCK == 0 {
        unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) };
        Some(RestoreFlags { fd, flags })
    } else {
        None
    };
    loop {
        let result = unsafe { read(fd, buffer.cast(), count) };
        if result >= 0 {
            return Ok(Ok(result as usize));
        }
        let code = errno();
        if code != EAGAIN && code != EINTR {
            return Ok(Err(code));
        }
        select_read(env, receiver, ne)?;
    }
}

fn io_array(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<Value> {
    if value.is_nil() {
        return Ok(crate::array_object::ArrayHandle::create(0, ne)?.1);
    }
    coerce_value(env, value, ValueConversion::Array, ne)
}

fn each_io(array: Value, mut visit: impl FnMut(Value) -> RubyResult<()>) -> RubyResult<()> {
    let mut index = 0;
    while let Some(io) = crate::array_object::ArrayHandle::from_value(array).and_then(|handle| handle.get(index)) {
        visit(io)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn descriptor_of(env: *mut c_void, io: Value, ne: Ne) -> RubyResult<c_int> {
    let io = coerce_value(env, io, ValueConversion::Io, ne)?;
    Ok(state_of(io).fileno)
}

fn fill_set(env: *mut c_void, array: Value, set: &mut FdSet, count: &mut c_int, ne: Ne) -> RubyResult<()> {
    each_io(array, |io| {
        let fd = descriptor_of(env, io, ne)?;
        set.insert(fd);
        *count = (*count).max(fd.wrapping_add(1));
        Ok(())
    })
}

fn any_closed(array: Value) -> bool {
    let mut closed = false;
    let _ = each_io(array, |io| {
        if unsafe { crate::object::is_io(io) } && state_of(io).closed {
            closed = true;
        }
        Ok(())
    });
    closed
}

fn ready_ios(env: *mut c_void, array: Value, set: &FdSet, ne: Ne) -> RubyResult<Value> {
    let (_, ready) = crate::array_object::ArrayHandle::create(0, ne)?;
    each_io(array, |io| {
        if set.contains(descriptor_of(env, io, ne)?) {
            send_with_arguments(env, ready, c"<<", &[io], ne)?;
        }
        Ok(())
    })?;
    Ok(ready)
}

// IO.select(read, write = nil, error = nil, timeout = nil).
fn select_ios(env: *mut c_void, read_ios: Value, write_ios: Value, error_ios: Value, timeout: Value, ne: Ne) -> RubyResult<Value> {
    let mut wait = Timeout { seconds: 0, microseconds: 0 };
    let mut wait_pointer: *mut Timeout = core::ptr::null_mut();
    if !timeout.is_nil() {
        let seconds = crate::numeric_double(env, coerce_value(env, timeout, ValueConversion::Float, ne)?, ne)?;
        if seconds < 0.0 {
            return integer_error(env, c"ArgumentError", c"time interval must not be negative", ne);
        }
        // An infinite timeout waits forever.
        if seconds.is_finite() {
            wait.seconds = seconds as i64;
            wait.microseconds = ((seconds - wait.seconds as f64) * 1_000_000.0) as core::ffi::c_long;
            wait_pointer = &mut wait;
        }
    }
    let (read_ios, write_ios, error_ios) = (io_array(env, read_ios, ne)?, io_array(env, write_ios, ne)?, io_array(env, error_ios, ne)?);
    let wake = unsafe { nat_rust_thread_wake_pipe() };
    let _sleeping = Sleeping::start();
    let (mut read_set, mut write_set, mut error_set);
    loop {
        let mut count: c_int = 0;
        read_set = FdSet::new();
        write_set = FdSet::new();
        error_set = FdSet::new();
        fill_set(env, read_ios, &mut read_set, &mut count, ne)?;
        fill_set(env, write_ios, &mut write_set, &mut count, ne)?;
        fill_set(env, error_ios, &mut error_set, &mut count, ne)?;
        read_set.insert(wake);
        count = count.max(wake.wrapping_add(1));
        let result = unsafe { select(count, &mut read_set, &mut write_set, &mut error_set, wait_pointer) };
        if result == -1 {
            let code = errno();
            if code == EINTR {
                continue;
            }
            return raise_errno(env, code, ne);
        }
        if result > 0 && read_set.contains(wake) {
            deliver_interrupts(env, ne)?;
            if any_closed(read_ios) || any_closed(write_ios) || any_closed(error_ios) {
                return integer_error(env, c"IOError", c"closed stream", ne);
            }
            continue;
        }
        if result == 0 {
            return Ok(Value::NIL);
        }
        break;
    }
    let readable = ready_ios(env, read_ios, &read_set, ne)?;
    let writable = ready_ios(env, write_ios, &write_set, ne)?;
    let errored = ready_ios(env, error_ios, &error_set, ne)?;
    let (_, result) = crate::array_object::ArrayHandle::create(3, ne)?;
    send_with_arguments(env, result, c"<<", &[readable], ne)?;
    send_with_arguments(env, result, c"<<", &[writable], ne)?;
    send_with_arguments(env, result, c"<<", &[errored], ne)?;
    Ok(result)
}

const WAIT_READABLE: i64 = 1;
const WAIT_WRITABLE: i64 = 4;

fn is_numeric(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<bool> {
    let numeric = top_level_constant(env, c"Numeric", ne)?;
    Ok(send_with_arguments(env, value, c"is_a?", &[numeric], ne)?.is_truthy())
}

// IO#wait(events, timeout), or IO#wait(timeout = nil, *modes) which
// returns self.
fn wait_io(env: *mut c_void, receiver: Value, args: MethodArgs, ne: Ne) -> RubyResult<Value> {
    open_state(env, receiver, ne)?;
    let mut events: i64 = 0;
    let mut timeout = Value::NIL;
    let mut return_self = false;
    if args.len() == 2 && unsafe { crate::object::is_integer(args.get(0)) } && is_numeric(env, args.get(1), ne)? {
        events = native_long(env, args.get(0), ne)?;
        timeout = args.get(1);
        if events <= 0 {
            return integer_error(env, c"ArgumentError", c"Events must be positive integer!", ne);
        }
    } else {
        return_self = true;
        let modes = [
            (c"r", WAIT_READABLE),
            (c"read", WAIT_READABLE),
            (c"readable", WAIT_READABLE),
            (c"w", WAIT_WRITABLE),
            (c"write", WAIT_WRITABLE),
            (c"writable", WAIT_WRITABLE),
            (c"rw", WAIT_READABLE | WAIT_WRITABLE),
            (c"read_write", WAIT_READABLE | WAIT_WRITABLE),
            (c"readable_writable", WAIT_READABLE | WAIT_WRITABLE),
        ];
        let mut index = 0;
        while index < args.len() {
            let value = args.get(index);
            index = index.wrapping_add(1);
            if value.is_nil() {
                continue;
            }
            if is_numeric(env, value, ne)? {
                if !timeout.is_nil() {
                    return integer_error(env, c"ArgumentError", c"timeout given more than once", ne);
                }
                timeout = value;
                continue;
            }
            if !unsafe { crate::object::is_symbol(value) } {
                return integer_error(env, c"ArgumentError", c"invalid input in IO#wait", ne);
            }
            let mut matched = None;
            let mut mode: usize = 0;
            while let Some(&(name, bits)) = modes.get(mode) {
                if intern_method_name(name, ne)?.to_bits() == value.to_bits() {
                    matched = Some(bits);
                    break;
                }
                mode = mode.wrapping_add(1);
            }
            match matched {
                Some(bits) => events |= bits,
                None => {
                    let message = crate::format_start(c"unsupported mode: ", ne)?;
                    send_with_arguments(env, message, c"<<", &[send_with_arguments(env, value, c"to_s", &[], ne)?], ne)?;
                    let class = top_level_constant(env, c"ArgumentError", ne)?;
                    let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
                    return unsafe { raise_prepared(env, exception.to_bits(), ne) };
                }
            }
        }
        if events == 0 {
            events = WAIT_READABLE;
        }
    }
    let empty = |ne| crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array);
    let read_ios = empty(ne)?;
    if events & WAIT_READABLE != 0 {
        send_with_arguments(env, read_ios, c"<<", &[receiver], ne)?;
    }
    let write_ios = empty(ne)?;
    if events & WAIT_WRITABLE != 0 {
        send_with_arguments(env, write_ios, c"<<", &[receiver], ne)?;
    }
    let selected = select_ios(env, read_ios, write_ios, Value::NIL, timeout, ne)?;
    let mut result: i64 = 0;
    if !selected.is_nil() {
        let ready = |index: i64| -> RubyResult<bool> {
            let list = send_with_arguments(env, selected, c"[]", &[Value::from_fixnum(index)], ne)?;
            Ok(!send_with_arguments(env, list, c"empty?", &[], ne)?.is_truthy())
        };
        if ready(0)? {
            result |= WAIT_READABLE;
        }
        if ready(1)? {
            result |= WAIT_WRITABLE;
        }
    }
    if result == 0 {
        return Ok(Value::NIL);
    }
    if return_self {
        return Ok(receiver);
    }
    Ok(Value::from_fixnum(result))
}

rust_method!(nat_rust_io_select, |env, _, args, _, _, ne| select_ios(env, args.get(0), args.get(1), args.get(2), args.get(3), ne));
rust_method!(nat_rust_io_wait, |env, receiver, args, _, _, ne| wait_io(env, receiver, args, ne));
rust_method!(nat_rust_io_wait_readable, |env, receiver, args, _, _, ne| {
    open_state(env, receiver, ne)?;
    let (_, read_ios) = crate::array_object::ArrayHandle::create(1, ne)?;
    send_with_arguments(env, read_ios, c"<<", &[receiver], ne)?;
    let selected = select_ios(env, read_ios, Value::NIL, Value::NIL, args.get(0), ne)?;
    Ok(if selected.is_nil() { Value::NIL } else { receiver })
});
rust_method!(nat_rust_io_wait_writable, |env, receiver, args, _, _, ne| {
    open_state(env, receiver, ne)?;
    let (_, write_ios) = crate::array_object::ArrayHandle::create(1, ne)?;
    send_with_arguments(env, write_ios, c"<<", &[receiver], ne)?;
    let selected = select_ios(env, Value::NIL, write_ios, Value::NIL, args.get(0), ne)?;
    Ok(if selected.is_nil() { Value::NIL } else { receiver })
});

/// # Safety
///
/// The environment and IO are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_io_select_read_operation(
    env: *mut c_void, receiver: Value, ne: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { crate::write_value_outcome(select_read(env, receiver, ne).map(|_| Value::NIL), payload) }
}

const O_CREAT_FLAG: c_int = crate::ioutil::CREATE;
const O_TRUNC_FLAG: c_int = crate::ioutil::TRUNCATE;

fn path_c_string(path: Value) -> Bytes {
    let (bytes, length) = string_span(path);
    let mut copy = Bytes::new();
    append_raw(&mut copy, bytes, length);
    copy.push(0);
    copy
}

// IO#reopen(path, mode = nil): reopens this stream's descriptor on a file.
fn reopen_path(env: *mut c_void, receiver: Value, path: Value, mode: Option<Value>, ne: Ne) -> RubyResult<Value> {
    let path = crate::dir_object::path_argument(env, path, ne)?;
    let state = state_of(receiver);
    let was_open = state.fileno >= 0 && !state.closed;
    let flags = if let Some(mode) = mode {
        let mut options = crate::ioutil::empty_options();
        crate::ioutil::parse_open_options(env, mode, Value::NIL, &mut options, ne)?;
        options.flags
    } else if was_open {
        // fcntl doesn't report the open-time O_CREAT and O_TRUNC, so add them
        // back as MRI's rb_io_fmode_oflags does.
        let mut flags = unsafe { fcntl(state.fileno, F_GETFL) };
        if flags < 0 {
            return raise_errno(env, errno(), ne);
        }
        flags |= crate::ioutil::CLOSE_ON_EXEC;
        if writable_flags(flags) && !readable_flags(flags) {
            flags |= O_CREAT_FLAG | O_TRUNC_FLAG;
        } else if writable_flags(flags) {
            flags |= O_CREAT_FLAG;
        }
        flags
    } else {
        O_RDONLY | crate::ioutil::CLOSE_ON_EXEC
    };
    let file = path_c_string(path);
    let new_fd = unsafe { open(file.data.cast(), flags, 0o666 as core::ffi::c_uint) };
    if new_fd < 0 {
        return raise_errno(env, errno(), ne);
    }
    let state = state_of(receiver);
    if was_open {
        if unsafe { dup2(new_fd, state.fileno) } < 0 {
            let code = errno();
            unsafe { close(new_fd) };
            return raise_errno(env, code, ne);
        }
        unsafe { close(new_fd) };
    } else {
        state.fileno = new_fd;
    }
    state.closed = false;
    clear_pending(receiver);
    let state = state_of(receiver);
    state.fmode = fmode_from_flags(flags);
    state.path = path.to_bits() as *mut c_void;
    // dup2 clears FD_CLOEXEC, and reopen always sets it on non-standard
    // streams.
    if state.fileno > STDERR_FILENO {
        set_close_on_exec(env, receiver, Value::from_bool(true), ne)?;
    }
    Ok(receiver)
}

// IO#reopen(other_io): shares another stream's descriptor and class.
fn reopen_io(env: *mut c_void, receiver: Value, other: Value, ne: Ne) -> RubyResult<Value> {
    let other = try_convert(env, other, ne)?;
    if other.to_bits() == receiver.to_bits() {
        return Ok(receiver);
    }
    if state_of(other).closed || state_of(receiver).closed {
        return integer_error(env, c"IOError", c"closed stream", ne);
    }
    // The other stream's visible position is its descriptor position less
    // what it has read ahead. Pipes and sockets can't seek, so lseek fails
    // and the position is left alone, as in MRI.
    let mut position: i64 = -1;
    if state_of(other).fmode & FMODE_READABLE != 0 {
        position = unsafe { lseek(state_of(other).fileno, 0, SEEK_CUR) };
        if position >= 0 {
            position = position.wrapping_sub(pending_length(other));
        }
    }
    state_of(receiver).fmode = state_of(other).fmode;
    unsafe { crate::object::adopt_class(receiver, other) };
    if !state_of(other).path.is_null() {
        state_of(receiver).path = state_of(other).path;
    }
    let (fd, other_fd) = (state_of(receiver).fileno, state_of(other).fileno);
    if fd != other_fd {
        if unsafe { dup2(other_fd, fd) } < 0 {
            return raise_errno(env, errno(), ne);
        }
        if fd > STDERR_FILENO {
            set_close_on_exec(env, receiver, Value::from_bool(true), ne)?;
        }
        if position >= 0 {
            if unsafe { lseek(fd, position, SEEK_SET) } < 0 {
                return raise_errno(env, errno(), ne);
            }
            clear_pending(receiver);
            clear_pending(other);
        }
    }
    Ok(receiver)
}

unsafe fn io_reopen(env: *mut c_void, receiver: Value, args: MethodArgs, _: Keywords, _: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let first = args.get(0);
    if args.len() > 1 || !(unsafe { crate::object::is_io(first) } || crate::responds_to(env, first, c"to_io", ne)?) {
        let mode = if args.len() > 1 { Some(args.get(1)) } else { None };
        return reopen_path(env, receiver, first, mode, ne);
    }
    reopen_io(env, receiver, first, ne)
}

rust_method!(nat_rust_io_reopen, io_reopen);

// Records a freshly opened descriptor's access mode for File#initialize.
pub(crate) fn set_open_state(receiver: Value, flags: c_int) {
    state_of(receiver).fmode = fmode_from_flags(flags);
}

pub(crate) fn set_descriptor(receiver: Value, fd: c_int, path: Option<Value>) {
    let state = state_of(receiver);
    state.fileno = fd;
    if let Some(path) = path {
        state.path = path.to_bits() as *mut c_void;
    }
}

const IO_STATE_OFFSET: usize = 48;
const IO_SIZE: usize = IO_STATE_OFFSET + core::mem::size_of::<IoState>();

unsafe fn io_state(io: Value) -> *mut IoState {
    (io.to_bits() as *const u8).wrapping_add(IO_STATE_OFFSET) as *mut IoState
}

fn allocate_io(klass: *mut c_void, kind: c_int, fileno: c_int, fmode: c_int, ne: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, kind, IO_SIZE, ne)?;
    let io = Value::from_bits(cell as u64);
    let state = IoState {
        external_encoding: core::ptr::null_mut(),
        internal_encoding: core::ptr::null_mut(),
        path: core::ptr::null_mut(),
        read_buffer: core::ptr::null_mut(),
        fileptr: core::ptr::null_mut(),
        fmode,
        fileno,
        pid: -1,
        lineno: 0,
        closed: false,
        autoclose: true,
    };
    unsafe { io_state(io).write(state) };
    Ok(io)
}

/// IO.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_io(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_io(klass.to_bits() as *mut c_void, crate::object::IO, -1, 0, native_exception), payload) }
}

/// File.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_file(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::write_value_outcome(allocate_io(klass.to_bits() as *mut c_void, crate::object::FILE, -1, 0, native_exception), payload) }
}

/// An IO for a standard stream, for startup.
#[no_mangle]
extern "C" fn nat_rust_new_standard_io(fileno: c_int, fmode: c_int) -> Value {
    extern "C" {
        fn abort() -> !;
    }
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Io) };
    match allocate_io(klass, crate::object::IO, fileno, fmode, core::ptr::null_mut()) {
        Ok(io) => io,
        Err(_) => unsafe { abort() },
    }
}

/// The descriptor of an IO, for native callers.
///
/// # Safety
///
/// `io` must be a live IO or File.
#[no_mangle]
unsafe extern "C" fn nat_rust_io_descriptor(io: Value) -> c_int {
    state_of(io).fileno
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = state_of(Value::from_bits(object as u64));
    let children = [state.external_encoding, state.internal_encoding, state.path, state.read_buffer];
    let mut index = 0;
    while let Some(&child) = children.get(index) {
        let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(child as u64), native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

// Closes the descriptor of a collected IO unless it's a standard stream or
// autoclose is off.
pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let state = state_of(Value::from_bits(object as u64));
    if state.fileno >= 0 && state.fileno <= STDERR_FILENO {
        return;
    }
    if state.autoclose && !state.closed && state.fileno != -1 {
        unsafe { close(state.fileno) };
        state.closed = true;
        state.fileno = -1;
    }
}
