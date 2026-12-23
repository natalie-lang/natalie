// Descriptor primitives behind the IO methods in src/io.rb. The C++
// IoObject embeds the state below so the collector can trace its
// encodings and path.

use crate::array_object::ArrayObject;
use crate::object::Gc;
use crate::{
    assert_not_frozen,
    byte_buffer::Bytes,
    encoding::nat_rust_binary_encoding,
    integer_methods::integer_error,
    read_global,
    rust_call::rust_call,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments, top_level_constant,
    value::intern_method_name,
    value::{coerce_value, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};

pub(crate) const FMODE_READABLE: c_int = 0x1;
pub(crate) const FMODE_WRITABLE: c_int = 0x2;
pub(crate) const FMODE_SYNC: c_int = 0x4;
const F_GETFD: c_int = 1;
const F_GETFL: c_int = 3;
const FD_CLOEXEC: c_int = 1;
const O_ACCMODE: c_int = 3;
const O_WRONLY: c_int = 1;
const O_RDONLY: c_int = 0;
const F_SETFL: c_int = 4;
const EINTR: c_int = 4;
#[cfg(target_os = "macos")]
const EAGAIN: c_int = 35;
#[cfg(not(target_os = "macos"))]
const EAGAIN: c_int = 11;
#[cfg(target_os = "macos")]
pub(crate) const O_NONBLOCK: c_int = 0x4;
#[cfg(not(target_os = "macos"))]
pub(crate) const O_NONBLOCK: c_int = 0x800;

// An IO or File is an object header followed by its IoState. Rust lays the
// object out itself; there's no C++ class.
#[repr(C)]
pub(crate) struct IoState {
    external_encoding: *mut c_void,
    internal_encoding: *mut c_void,
    path: *mut c_void,
    read_buffer: *mut c_void,
    fileptr: *mut c_void,
    extension_stdio: *mut c_void,
    fmode: c_int,
    fileno: c_int,
    pid: c_int,
    lineno: c_int,
    closed: bool,
    autoclose: bool,
}

extern "C" {
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
    #[cfg(not(target_os = "macos"))]
    fn posix_fadvise(fd: c_int, offset: i64, length: i64, advice: c_int) -> c_int;
    fn read(fd: c_int, buffer: *mut c_void, count: usize) -> isize;
    fn select(count: c_int, read: *mut FdSet, write: *mut FdSet, error: *mut FdSet, timeout: *mut Timeout) -> c_int;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn nat_pclose2(file: *mut c_void, pid: c_int) -> c_int;
    fn fileno(file: *mut c_void) -> c_int;
}

fn errno_value() -> Value {
    Value::from_fixnum((crate::sys::errno() as i64).wrapping_neg())
}

fn errno() -> c_int {
    crate::sys::errno()
}

// A copy of a String's bytes, for use across writes and Ruby calls.
fn string_bytes(string: Value) -> alloc::vec::Vec<u8> {
    crate::string_object::string_to_vec(string.to_bits() as *mut c_void)
}

fn string_len(string: Value) -> usize {
    crate::string_object::string_length_at(string.to_bits() as *mut c_void)
}

fn with_string_bytes<R>(string: Value, read: impl FnOnce(&[u8]) -> R) -> R {
    crate::string_object::with_string_bytes(string.to_bits() as *mut c_void, read)
}

fn check_open(env: crate::env::EnvRef, state: &IoState) -> RubyResult<()> {
    if state.closed {
        return integer_error(env, c"IOError", c"closed stream");
    }
    Ok(())
}

// Writes every byte, retrying after EINTR and EAGAIN. Returns the byte count
// or the negated errno.
fn write_all(fd: c_int, bytes: &[u8]) -> i64 {
    let mut written: usize = 0;
    while written < bytes.len() {
        let result = crate::sys::write_bytes(fd, &bytes[written..]);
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
    let bytes = string_bytes(string);
    if bytes.is_empty() && skip_empty {
        return Value::from_fixnum(0);
    }
    let result = crate::sys::write_bytes(fd, &bytes);
    if result < 0 {
        errno_value()
    } else {
        Value::from_fixnum(result as i64)
    }
}

// The byte offset of `needle` in `haystack`, ignoring encodings.
fn byte_index(haystack: Value, needle: Value, start: usize) -> Option<usize> {
    with_string_bytes(haystack, |bytes| {
        with_string_bytes(needle, |pattern| {
            if pattern.is_empty() {
                return (start <= bytes.len()).then_some(start);
            }
            let tail = bytes.get(start..)?;
            tail.windows(pattern.len()).position(|window| window == pattern).map(|offset| offset.wrapping_add(start))
        })
    })
}

fn binary_string(bytes: &[u8]) -> RubyResult<Value> {
    crate::string_object::string_from_slice(bytes, nat_rust_binary_encoding())
}

fn push_decimal(output: &mut Bytes, number: i64) {
    if number < 0 {
        output.push(b'-');
    }
    let start = output.len();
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
fn read_length(env: crate::env::EnvRef, length: Value) -> RubyResult<usize> {
    let integer = coerce_value(env, length, ValueConversion::Integer)?;
    let Some(count) = integer.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'unsigned long'");
    };
    if count < 0 {
        let mut message = Bytes::new();
        message.extend(b"negative length ");
        push_decimal(&mut message, count);
        message.extend(b" given");
        crate::array_packer::argument_error_bytes(env, &message)?;
    }
    Ok(count as usize)
}

fn output_buffer(env: crate::env::EnvRef, buffer: Value) -> RubyResult<Value> {
    if buffer.is_nil() {
        return Ok(buffer);
    }
    let buffer = coerce_value(env, buffer, ValueConversion::String)?;
    assert_not_frozen(env, buffer)?;
    Ok(buffer)
}

// Returns `bytes` in the caller's buffer, keeping its encoding, or in a new
// binary String.
fn deliver(buffer: Value, bytes: &[u8]) -> RubyResult<Value> {
    if buffer.is_nil() {
        return binary_string(bytes);
    }
    set_string_bytes(buffer, bytes);
    Ok(buffer)
}

fn raise_named(env: crate::env::EnvRef, class: &core::ffi::CStr, arguments: &[Value]) -> RubyResult<Value> {
    let io = top_level_constant(env, c"IO")?;
    let name = intern_method_name(class)?;
    let class = send_with_arguments(env, io, c"const_get", &[name])?;
    let exception = send_with_arguments(env, class, c"new", arguments)?;
    crate::env::raise_exception(env, exception)
}

fn raise_errno(env: crate::env::EnvRef, code: c_int) -> RubyResult<Value> {
    let class = top_level_constant(env, c"SystemCallError")?;
    let exception = send_with_arguments(env, class, c"exception", &[Value::from_fixnum(code as i64)])?;
    crate::env::raise_exception(env, exception)
}

// read(2) reports EBADF on a write-only descriptor, which Ruby reports as
// an IOError.
fn read_failed(env: crate::env::EnvRef, receiver: Value, code: c_int) -> RubyResult<Value> {
    let name = intern_method_name(c"@read_closed")?;
    let read_closed = send_with_arguments(env, receiver, c"instance_variable_get", &[name])?;
    let state = state_of(receiver);
    if read_closed.is_truthy() || crate::sys::fcntl(state.fileno, F_GETFL, 0) & O_ACCMODE == O_WRONLY {
        return integer_error(env, c"IOError", c"not opened for reading");
    }
    raise_errno(env, code)
}

fn end_of_file<T>(env: crate::env::EnvRef) -> RubyResult<T> {
    integer_error(env, c"EOFError", c"end of file reached")
}

// Reads up to `count` bytes once, waiting for input unless `nonblock` is
// set. Returns the byte count or the errno.
fn read_once(
    env: crate::env::EnvRef,
    receiver: Value,
    output: &mut Bytes,
    count: usize,
    nonblock: bool,
) -> RubyResult<Result<usize, c_int>> {
    let start = output.len();
    let mut index = 0;
    while index < count {
        output.push(0);
        index = index.wrapping_add(1);
    }
    let target = output.as_mut_ptr().wrapping_add(start);
    let result = if nonblock {
        let state = state_of(receiver);
        let flags = crate::sys::fcntl(state.fileno, F_GETFL, 0);
        if flags >= 0 && flags & O_NONBLOCK == 0 {
            crate::sys::fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK);
        }
        let result = unsafe { read(state.fileno, target.cast(), count) };
        if result < 0 {
            Err(errno())
        } else {
            Ok(result as usize)
        }
    } else {
        blocking_read(env, receiver, target, count)?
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
    let state = state_of(receiver);
    if state.read_buffer.is_null() {
        return;
    }
    let pending = Value::from_bits(state.read_buffer as u64);
    let bytes = string_bytes(pending);
    let taken = bytes.len().min(count);
    output.extend(&bytes[..taken]);
    set_string_bytes(pending, &bytes[taken..]);
}

fn check_readable_mode(env: crate::env::EnvRef, receiver: Value) -> RubyResult<()> {
    let state = state_of(receiver);
    check_open(env, state)?;
    if state.fmode & FMODE_READABLE == 0 {
        return integer_error(env, c"IOError", c"not opened for reading");
    }
    Ok(())
}

fn partial_read(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, nonblock: bool, raise_exceptions: bool) -> RubyResult<Value> {
    let count = read_length(env, args.get(0))?;
    let buffer = output_buffer(env, args.get(1))?;
    check_readable_mode(env, receiver)?;

    let mut output = Bytes::new();
    drain_pending(receiver, &mut output, count);
    if output.len() > 0 || count == 0 {
        return deliver(buffer, &output);
    }
    match read_once(env, receiver, &mut output, count, nonblock)? {
        Err(code) if nonblock && code == EAGAIN => {
            if !raise_exceptions {
                return intern_method_name(c"wait_readable");
            }
            raise_named(env, c"EAGAINWaitReadable", &[])
        }
        Err(code) => read_failed(env, receiver, code),
        Ok(0) => {
            if !raise_exceptions {
                return Ok(Value::NIL);
            }
            if !buffer.is_nil() {
                clear_string(buffer);
            }
            end_of_file(env)
        }
        Ok(_) => deliver(buffer, &output),
    }
}

fn read_io(env: crate::env::EnvRef, receiver: Value, args: MethodArgs) -> RubyResult<Value> {
    let state = state_of(receiver);
    check_open(env, state)?;
    let buffer = output_buffer(env, args.get(1))?;
    let length = args.get(0);
    let mut output = Bytes::new();

    if !length.is_nil() {
        let count = read_length(env, length)?;
        drain_pending(receiver, &mut output, count);
        if output.len() < count {
            let wanted = count.wrapping_sub(output.len());
            if let Err(code) = read_once(env, receiver, &mut output, wanted, false)? {
                return read_failed(env, receiver, code);
            }
        }
        if output.len() == 0 && count != 0 {
            if !buffer.is_nil() {
                clear_string(buffer);
            }
            return Ok(Value::NIL);
        }
        return deliver(buffer, &output);
    }

    drain_pending(receiver, &mut output, usize::MAX);
    let mut first = true;
    loop {
        match read_once(env, receiver, &mut output, READ_CHUNK, false)? {
            Err(code) if first => return read_failed(env, receiver, code),
            Err(code) => return raise_errno(env, code),
            Ok(0) => break,
            Ok(_) => first = false,
        }
    }
    if !buffer.is_nil() {
        set_string_bytes(buffer, &output);
        return Ok(buffer);
    }
    // IO#external_encoding falls back to the default external encoding.
    let encoding = send_with_arguments(env, receiver, c"external_encoding", &[])?;
    let encoding = if encoding.is_nil() { crate::string_object::utf8_encoding() } else { encoding.to_bits() as *mut c_void };
    crate::string_object::string_from_slice(&output[..], encoding)
}

const READ_CHUNK: usize = 65_536;

fn write_objects(env: crate::env::EnvRef, receiver: Value, args: MethodArgs) -> RubyResult<Value> {
    let count = args.len();
    let mut total: i64 = 0;
    let mut index = 0;
    while index < count {
        let state = state_of(receiver);
        check_open(env, state)?;
        let object = args.get(index);
        let string = coerce_value(env, object, ValueConversion::Stringify)?;
        let bytes = string_bytes(string);
        if !bytes.is_empty() {
            let state = state_of(receiver);
            let result = write_all(state.fileno, &bytes);
            if result < 0 {
                write_failed(env, receiver, result.wrapping_neg() as c_int)?;
            }
            if state.fmode & FMODE_SYNC != 0 {
                crate::sys::fsync(state.fileno);
            }
            total = total.wrapping_add(result);
        }
        index = index.wrapping_add(1);
    }
    Ok(Value::from_fixnum(total))
}

fn io_read(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    read_io(env, receiver, args)
}

fn io_readpartial(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    partial_read(env, receiver, args, false, true)
}

// Keywords: exception.
fn io_read_nonblock(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    _: crate::Block<'_>,
) -> RubyResult<Value> {
    let raise_exceptions = keywords.get(0).map_or(true, |value| value.is_truthy());
    partial_read(env, receiver, args, true, raise_exceptions)
}

fn io_write(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    write_objects(env, receiver, args)
}

rust_method!(nat_rust_io_read, io_read);
rust_method!(nat_rust_io_readpartial, io_readpartial);
rust_method!(nat_rust_io_read_nonblock, io_read_nonblock);
rust_method!(nat_rust_io_write, io_write);

// Callers must not hold the reference across another `state_of` call for
// the same IO.
fn state_of<'a>(receiver: Value) -> &'a mut IoState {
    if !crate::object::has_object_type(receiver, &[crate::object::IO, crate::object::FILE]) {
        crate::abort();
    }
    unsafe { &mut *io_state(receiver) }
}

fn open_state<'a>(env: crate::env::EnvRef, receiver: Value) -> RubyResult<&'a mut IoState> {
    let state = state_of(receiver);
    check_open(env, state)?;
    Ok(state)
}

extern "C" {
    fn nat_cext_open_stdio(fd: c_int, mode: c_int) -> *mut c_void;
    fn fclose(stream: *mut c_void) -> c_int;
}

pub(crate) fn c_api_open_io(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    if !crate::object::is_io(receiver) {
        return integer_error(env, c"TypeError", c"expected an IO");
    }
    open_state(env, receiver)?;
    Ok(receiver)
}

pub(crate) fn c_api_check_mode(env: crate::env::EnvRef, receiver: Value, writable: bool) -> RubyResult<()> {
    let state = open_state(env, receiver)?;
    if writable && state.fmode & FMODE_WRITABLE == 0 {
        return integer_error(env, c"IOError", c"not opened for writing");
    }
    if !writable && state.fmode & FMODE_READABLE == 0 {
        return integer_error(env, c"IOError", c"not opened for reading");
    }
    Ok(())
}

pub(crate) fn c_api_stdio(env: crate::env::EnvRef, receiver: Value) -> RubyResult<*mut c_void> {
    let _lock = crate::gc::GcLock::new();
    let state = open_state(env, receiver)?;
    if !state.fileptr.is_null() {
        return Ok(state.fileptr);
    }
    if state.extension_stdio.is_null() {
        state.extension_stdio = unsafe { nat_cext_open_stdio(state.fileno, state.fmode & (FMODE_READABLE | FMODE_WRITABLE)) };
        if state.extension_stdio.is_null() {
            return crate::errors::raise_errno_code(env, errno());
        }
    }
    Ok(state.extension_stdio)
}

fn close_extension_stdio(state: &mut IoState) {
    if !state.extension_stdio.is_null() {
        unsafe { fclose(state.extension_stdio) };
        state.extension_stdio = core::ptr::null_mut();
    }
}

pub(crate) fn c_api_descriptor(env: crate::env::EnvRef, value: Value) -> RubyResult<c_int> {
    if crate::object::is_io(value) {
        return Ok(open_state(env, value)?.fileno);
    }
    if let Some(descriptor) = crate::value::call_optional_conversion(env, value, c"fileno")? {
        return native_int(env, descriptor).map(|fd| fd as c_int);
    }
    use crate::errors::Part;
    crate::errors::raise(env, c"TypeError", &[Part::Text(b"expected IO or #fileno, "), Part::ClassOf(value), Part::Text(b" given")])
}

// Open, and readable by its descriptor's access mode.
fn reading_state<'a>(env: crate::env::EnvRef, receiver: Value) -> RubyResult<&'a mut IoState> {
    let state = open_state(env, receiver)?;
    if crate::sys::fcntl(state.fileno, F_GETFL, 0) & O_ACCMODE == O_WRONLY {
        return integer_error(env, c"IOError", c"not opened for reading");
    }
    Ok(state)
}

fn native_long(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let integer = coerce_value(env, value, ValueConversion::Integer)?;
    match integer.as_fixnum() {
        Some(number) => Ok(number),
        None => integer_error(env, c"RangeError", c"bignum too big to convert into 'long'"),
    }
}

// An Integer argument that must fit a C int, as MRI's NUM2INT checks.
fn native_int(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let number = native_long(env, value)?;
    if number < i32::MIN as i64 {
        return integer_error(env, c"RangeError", c"integer too small to convert to 'int'");
    }
    if number > i32::MAX as i64 {
        return integer_error(env, c"RangeError", c"integer too big to convert to 'int'");
    }
    Ok(number)
}

fn write_failed(env: crate::env::EnvRef, receiver: Value, code: c_int) -> RubyResult<Value> {
    let name = intern_method_name(c"@write_closed")?;
    let write_closed = send_with_arguments(env, receiver, c"instance_variable_get", &[name])?;
    let state = state_of(receiver);
    if write_closed.is_truthy() || crate::sys::fcntl(state.fileno, F_GETFL, 0) & O_ACCMODE == O_RDONLY {
        return integer_error(env, c"IOError", c"not opened for writing");
    }
    raise_errno(env, code)
}

fn clear_string(string: Value) {
    set_string_bytes(string, &[]);
}

// Replaces a buffer String's bytes. Allocation failure aborts, as it did in
// the C++ helper this replaced.
fn set_string_bytes(string: Value, bytes: &[u8]) {
    if crate::string_object::set_slice(string.to_bits() as *mut c_void, bytes).is_err() {
        crate::abort();
    }
}

fn pending_buffer(receiver: Value) -> RubyResult<Value> {
    if state_of(receiver).read_buffer.is_null() {
        let buffer = crate::string_object::string_from_slice(b"", crate::encoding::nat_rust_binary_encoding())?;
        state_of(receiver).read_buffer = buffer.to_bits() as *mut c_void;
    }
    Ok(Value::from_bits(state_of(receiver).read_buffer as u64))
}

fn pending_is_empty(receiver: Value) -> bool {
    let state = state_of(receiver);
    state.read_buffer.is_null() || string_len(Value::from_bits(state.read_buffer as u64)) == 0
}

fn prepend_pending(receiver: Value, bytes: &[u8]) -> RubyResult<()> {
    let pending = pending_buffer(receiver)?;
    let mut combined = Bytes::new();
    combined.extend(bytes);
    combined.extend(&string_bytes(pending));
    set_string_bytes(pending, &combined);
    Ok(())
}

// Up to `count` bytes, from the read-ahead buffer first.
fn read_bytes(env: crate::env::EnvRef, receiver: Value, count: usize) -> RubyResult<Bytes> {
    let mut output = Bytes::new();
    drain_pending(receiver, &mut output, count);
    if output.len() < count {
        let wanted = count.wrapping_sub(output.len());
        if let Err(code) = read_once(env, receiver, &mut output, wanted, false)? {
            read_failed(env, receiver, code)?;
        }
    }
    Ok(output)
}

fn file_bom_encoding(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Option<Value>> {
    const MARKS: [(&[u8], &[u8]); 5] = [
        (b"\x00\x00\xfe\xff", b"UTF-32BE"),
        (b"\xff\xfe\x00\x00", b"UTF-32LE"),
        (b"\xef\xbb\xbf", b"UTF-8"),
        (b"\xfe\xff", b"UTF-16BE"),
        (b"\xff\xfe", b"UTF-16LE"),
    ];
    if state_of(receiver).fmode & FMODE_READABLE == 0 {
        return Ok(None);
    }

    let mut prefix = [0; 4];
    let mut count = 0;
    while MARKS.iter().any(|(mark, _)| mark.len() > count && mark.starts_with(&prefix[..count])) {
        let byte = read_bytes(env, receiver, 1)?;
        let Some(&byte) = byte.first() else { break };
        prefix[count] = byte;
        count += 1;
    }
    let matched = MARKS.iter().find(|(mark, _)| prefix[..count].starts_with(mark));
    let consumed = matched.map_or(0, |(mark, _)| mark.len());
    if consumed < count {
        prepend_pending(receiver, &prefix[consumed..count])?;
    }
    Ok(matched.map(|(_, name)| Value::from_bits(crate::encoding::encoding_named(name) as u64)))
}

pub(crate) fn set_file_encoding_from_bom(env: crate::env::EnvRef, receiver: Value, internal: Value) -> RubyResult<()> {
    if let Some(external) = file_bom_encoding(env, receiver)? {
        set_encoding(env, receiver, Some(external), Some(internal))?;
    }
    Ok(())
}

crate::rust_call::rust_call!(nat_rust_io_apply_file_bom, |env, _, args| {
    set_file_encoding_from_bom(env, args.get(0), args.get(1))?;
    Ok(Value::NIL)
});

// The encoding of strings read from the stream. IO#external_encoding falls
// back to the default external encoding.
fn read_encoding(env: crate::env::EnvRef, receiver: Value) -> RubyResult<*mut c_void> {
    let encoding = send_with_arguments(env, receiver, c"external_encoding", &[])?;
    if encoding.is_nil() {
        return Ok(crate::string_object::utf8_encoding());
    }
    Ok(encoding.to_bits() as *mut c_void)
}

fn find_bytes(haystack: &[u8], pattern: &[u8]) -> Option<usize> {
    if pattern.is_empty() {
        return Some(0);
    }
    haystack.windows(pattern.len()).position(|window| window == pattern)
}

fn valid_in_encoding(env: crate::env::EnvRef, line: &Bytes, encoding: *mut c_void) -> RubyResult<bool> {
    let candidate = crate::string_object::string_from_slice(&line[..], encoding)?;
    Ok(send_with_arguments(env, candidate, c"valid_encoding?", &[])?.is_truthy())
}

// One line, as IO#gets reads it, without touching lineno, $., or $_.
fn read_line(env: crate::env::EnvRef, receiver: Value, separator: Value, limit: Option<i64>, chomp: bool) -> RubyResult<Value> {
    let encoding = read_encoding(env, receiver)?;
    if separator.is_nil() {
        let contents = match limit {
            Some(limit) => read_bytes(env, receiver, limit.max(0) as usize)?,
            None => {
                let mut output = Bytes::new();
                drain_pending(receiver, &mut output, usize::MAX);
                loop {
                    match read_once(env, receiver, &mut output, READ_CHUNK, false)? {
                        Err(code) => return read_failed(env, receiver, code),
                        Ok(0) => break,
                        Ok(_) => {}
                    }
                }
                output
            }
        };
        if contents.len() == 0 && limit != Some(0) {
            return Ok(Value::NIL);
        }
        return crate::string_object::string_from_slice(&contents[..], encoding);
    }

    if limit == Some(0) {
        return crate::string_object::string_from_slice(&[], encoding);
    }
    let pattern = string_bytes(separator);
    let pattern_length = pattern.len();
    let chunk_size = limit.map_or(1024, |limit| limit.max(0) as usize);
    let mut line = Bytes::new();
    let mut found;
    loop {
        let pending = pending_buffer(receiver)?;
        if byte_index(pending, separator, 0).is_some() {
            line.extend(&string_bytes(pending));
            clear_string(pending);
        } else {
            let chunk = read_bytes(env, receiver, chunk_size)?;
            if chunk.len() == 0 {
                if line.len() == 0 {
                    return Ok(Value::NIL);
                }
                found = None;
                break;
            }
            line.extend(&chunk);
        }
        found = find_bytes(&line, &pattern);
        if limit.is_some() || found.is_some() {
            break;
        }
    }

    // A limit that splits a character reads up to 16 more bytes to finish it.
    if limit.is_some() && found.is_none() {
        let mut extra: usize = 0;
        while extra < 16 && !valid_in_encoding(env, &line, encoding)? {
            let byte = read_bytes(env, receiver, 1)?;
            if byte.len() == 0 {
                break;
            }
            line.extend(&byte);
            extra = extra.wrapping_add(1);
        }
    }

    let mut length = line.len();
    if let Some(index) = found {
        let end = index.wrapping_add(pattern_length);
        prepend_pending(receiver, &line[end..])?;
        length = if chomp { index } else { end };
    }
    crate::string_object::string_from_slice(&line[..length], encoding)
}

// gets and readline take (separator = $/, limit = nil), where a lone Integer
// is the limit and an empty separator means paragraphs.
fn line_arguments(env: crate::env::EnvRef, args: MethodArgs) -> RubyResult<(Value, Option<i64>)> {
    let mut separator = read_global(env, c"$/")?;
    let mut limit = args.get(1);
    if args.len() > 0 {
        let value = args.get(0);
        if value.is_nil() {
            separator = Value::NIL;
        } else if value.as_fixnum().is_some() || crate::responds_to(env, value, c"to_int")? {
            limit = value;
        } else {
            separator = coerce_value(env, value, ValueConversion::String)?;
            if string_len(separator) == 0 {
                separator = crate::format_start(c"\n\n")?;
            }
        }
    }
    let limit = if limit.is_nil() { None } else { Some(native_long(env, limit)?) };
    Ok((separator, limit))
}

fn io_fcntl(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    let command = native_int(env, args.get(0))? as c_int;
    let value = args.get(1);
    let result = if value.is_nil() {
        unsafe { fcntl(fd, command) }
    } else if crate::object::is_string(value) {
        unsafe { fcntl(fd, command, crate::string_object::string_bytes_address(value.to_bits() as *mut c_void) as *const c_char) }
    } else {
        let number = native_int(env, value)? as c_int;
        unsafe { fcntl(fd, command, number) }
    };
    if result < 0 {
        return raise_errno(env, errno());
    }
    Ok(Value::from_fixnum(result as i64))
}

fn io_fsync(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    if crate::sys::fsync(fd) < 0 {
        return raise_errno(env, errno());
    }
    Ok(Value::from_fixnum(0))
}

fn io_fdatasync(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let _fd = open_state(env, receiver)?.fileno;
    #[cfg(not(target_os = "macos"))]
    if unsafe { crate::sys::fdatasync(_fd) } < 0 {
        return raise_errno(env, errno());
    }
    Ok(Value::from_fixnum(0))
}

fn io_close_on_exec(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    let flags = crate::sys::fcntl(fd, F_GETFD, 0);
    if flags < 0 {
        return raise_errno(env, errno());
    }
    Ok(Value::from_bool(flags & FD_CLOEXEC != 0))
}

fn io_isatty(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    Ok(Value::from_bool(crate::sys::isatty(fd) == 1))
}

// In POSIX_FADV_* order on Linux.
const ADVICE: [&core::ffi::CStr; 6] = [c"normal", c"random", c"sequential", c"willneed", c"dontneed", c"noreuse"];

fn io_advise(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let _fd = open_state(env, receiver)?.fileno;
    let advice = args.get(0);
    if !crate::object::is_symbol(advice) {
        return crate::value::conversion_error(env, advice, c"Symbol", crate::value::ConversionError::Implicit);
    }
    let offset = if args.len() > 1 { native_long(env, args.get(1))? } else { 0 };
    let length = if args.len() > 2 { native_long(env, args.get(2))? } else { 0 };
    let mut index: usize = 0;
    while let Some(name) = ADVICE.get(index) {
        if intern_method_name(name)?.to_bits() == advice.to_bits() {
            break;
        }
        index = index.wrapping_add(1);
    }
    if index >= ADVICE.len() {
        let inspected = send_with_arguments(env, advice, c"inspect", &[])?;
        let message = crate::format_start(c"Unsupported advice: ")?;
        send_with_arguments(env, message, c"<<", &[inspected])?;
        let class = top_level_constant(env, c"NotImplementedError")?;
        let exception = send_with_arguments(env, class, c"new", &[message])?;
        return crate::env::raise_exception(env, exception);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let result = unsafe { posix_fadvise(_fd, offset, length, index as c_int) };
        if result != 0 {
            return raise_errno(env, result);
        }
    }
    let _ = (offset, length);
    Ok(Value::NIL)
}

fn io_pid(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let state = state_of(receiver);
    if state.pid == -1 {
        return Ok(Value::NIL);
    }
    check_open(env, state)?;
    Ok(Value::from_fixnum(state.pid as i64))
}

fn io_lineno(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    Ok(Value::from_fixnum(reading_state(env, receiver)?.lineno as i64))
}

fn io_set_lineno(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    reading_state(env, receiver)?;
    let number = native_int(env, args.get(0))?;
    state_of(receiver).lineno = number as c_int;
    Ok(args.get(0))
}

fn io_autoclose(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    Ok(Value::from_bool(open_state(env, receiver)?.autoclose))
}

fn io_binmode_p(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let state = open_state(env, receiver)?;
    Ok(Value::from_bool(state.external_encoding == nat_rust_binary_encoding()))
}

fn io_sync(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    Ok(Value::from_bool(open_state(env, receiver)?.fmode & FMODE_SYNC != 0))
}

fn io_set_sync(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let state = open_state(env, receiver)?;
    if args.get(0).is_truthy() {
        state.fmode |= FMODE_SYNC;
    } else {
        state.fmode &= !FMODE_SYNC;
    }
    Ok(args.get(0))
}

fn io_inspect(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let state = state_of(receiver);
    let class = send_with_arguments(env, receiver, c"class", &[])?;
    let class_name = send_with_arguments(env, class, c"inspect", &[])?;
    let output = crate::format_start(c"#<")?;
    let append = |text: Value| send_with_arguments(env, output, c"<<", &[text]);
    append(class_name)?;
    append(crate::format_start(c":")?)?;
    if !state.path.is_null() {
        append(Value::from_bits(state.path as u64))?;
        if state.closed {
            append(crate::format_start(c" (closed)")?)?;
        }
    } else if state.closed {
        append(crate::format_start(c"(closed)")?)?;
    } else {
        let mut text = Bytes::new();
        text.extend(b"fd ");
        push_decimal(&mut text, state.fileno as i64);
        append(binary_string(&text)?)?;
    }
    append(crate::format_start(c">")?)?;
    Ok(output)
}

fn io_syswrite(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify)?;
    let state = state_of(receiver);
    let result = single_write(state.fileno, string, true);
    if let Some(number) = result.as_fixnum().filter(|number| *number < 0) {
        return write_failed(env, receiver, number.wrapping_neg() as c_int);
    }
    if state.fmode & FMODE_SYNC != 0 {
        crate::sys::fsync(state.fileno);
    }
    Ok(result)
}

// Keywords: exception.
fn io_write_nonblock(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    _: crate::Block<'_>,
) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify)?;
    let state = state_of(receiver);
    let flags = crate::sys::fcntl(state.fileno, F_GETFL, 0);
    if flags >= 0 && flags & O_NONBLOCK == 0 {
        crate::sys::fcntl(state.fileno, F_SETFL, flags | O_NONBLOCK);
    }
    let result = single_write(state.fileno, string, false);
    let Some(code) = result.as_fixnum().filter(|number| *number < 0).map(|number| number.wrapping_neg() as c_int) else {
        return Ok(result);
    };
    if code == EAGAIN {
        if !keywords.get(0).map_or(true, |value| value.is_truthy()) {
            return intern_method_name(c"wait_writable");
        }
        return raise_named(env, c"EAGAINWaitWritable", &[]);
    }
    write_failed(env, receiver, code)
}

fn io_pwrite(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    if crate::sys::fcntl(fd, F_GETFL, 0) & O_ACCMODE == O_RDONLY {
        return integer_error(env, c"IOError", c"not opened for writing");
    }
    let offset = native_long(env, args.get(1))?;
    let string = coerce_value(env, args.get(0), ValueConversion::Stringify)?;
    let result = crate::sys::pwrite_bytes(state_of(receiver).fileno, &string_bytes(string), offset);
    if result < 0 {
        return raise_errno(env, errno());
    }
    Ok(Value::from_fixnum(result as i64))
}

// Keywords: chomp. Updates lineno, $., and $_.
fn io_gets(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, keywords: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let chomp = keywords.get(0).is_some_and(|value| value.is_truthy());
    let (separator, limit) = line_arguments(env, args)?;
    let line = read_line(env, receiver, separator, limit, chomp)?;
    if !line.is_nil() {
        let state = state_of(receiver);
        state.lineno = state.lineno.wrapping_add(1);
        crate::write_global(env, c"$.", Value::from_fixnum(state.lineno as i64))?;
    }
    crate::write_global(env, c"$_", line)?;
    Ok(line)
}

fn io_readline(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let line = io_gets(env, receiver, args, keywords, block)?;
    if line.is_nil() {
        return end_of_file(env);
    }
    Ok(line)
}

fn io_getc(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let separator = read_global(env, c"$/")?;
    let line = read_line(env, receiver, separator, Some(1024), false)?;
    if line.is_nil() {
        return Ok(line);
    }
    let character = send_with_arguments(env, line, c"chr", &[])?;
    let bytes = string_bytes(line);
    let used = string_len(character).min(bytes.len());
    prepend_pending(receiver, &bytes[used..])?;
    Ok(character)
}

fn io_getbyte(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let byte = read_bytes(env, receiver, 1)?;
    Ok(byte.first().map_or(Value::NIL, |&byte| Value::from_fixnum(i64::from(byte))))
}

fn io_readbyte(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let byte = io_getbyte(env, receiver, args, keywords, block)?;
    if byte.is_nil() {
        return end_of_file(env);
    }
    Ok(byte)
}

fn io_each_byte(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    if block.is_null() {
        let name = intern_method_name(c"each_byte")?;
        return send_with_arguments(env, receiver, c"enum_for", &[name]);
    }
    let runner = block;
    loop {
        let byte = io_getbyte(env, receiver, args, keywords, crate::Block::empty(env))?;
        if byte.is_nil() {
            return Ok(receiver);
        }
        runner.run(&[byte])?;
    }
}

fn unget_bytes(env: crate::env::EnvRef, receiver: Value, value: Value) -> RubyResult<Value> {
    reading_state(env, receiver)?;
    if value.is_nil() {
        return Ok(Value::NIL);
    }
    if crate::object::is_integer(value) {
        let byte = match value.as_fixnum() {
            Some(number) if number <= 0xff => (number & 0xff) as u8,
            _ => 0xff,
        };
        prepend_pending(receiver, &[byte])?;
    } else {
        let string = coerce_value(env, value, ValueConversion::String)?;
        prepend_pending(receiver, &string_bytes(string))?;
    }
    Ok(Value::NIL)
}

fn io_ungetbyte(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    unget_bytes(env, receiver, args.get(0))
}

// An Integer is a codepoint in the external encoding.
fn io_ungetc(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let value = args.get(0);
    if !crate::object::is_integer(value) {
        let string = coerce_value(env, value, ValueConversion::String)?;
        return unget_bytes(env, receiver, string);
    }
    reading_state(env, receiver)?;
    let encoding = state_of(receiver).external_encoding;
    let encoding = if encoding.is_null() {
        let class = top_level_constant(env, c"Encoding")?;
        send_with_arguments(env, class, c"default_external", &[])?
    } else {
        Value::from_bits(encoding as u64)
    };
    let character = send_with_arguments(env, value, c"chr", &[encoding])?;
    prepend_pending(receiver, &string_bytes(character))?;
    Ok(Value::NIL)
}

fn io_eof(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    reading_state(env, receiver)?;
    if !pending_is_empty(receiver) {
        return Ok(Value::from_bool(false));
    }
    // An empty pipe may still have a writer. Wait for a byte or EOF and
    // leave any byte we read in the same buffer used by gets and ungetbyte.
    let byte = read_bytes(env, receiver, 1)?;
    if byte.len() == 0 {
        return Ok(Value::from_bool(true));
    }
    prepend_pending(receiver, &byte)?;
    Ok(Value::from_bool(false))
}

fn io_sysread(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let count = read_length(env, args.get(0))?;
    let buffer = args.get(1);
    if count == 0 && !buffer.is_nil() {
        return Ok(buffer);
    }
    if !pending_is_empty(receiver) {
        return integer_error(env, c"IOError", c"sysread for buffered IO");
    }
    let result = read_io(env, receiver, args)?;
    if result.is_nil() {
        return end_of_file(env);
    }
    Ok(result)
}

fn io_pread(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    reading_state(env, receiver)?;
    let count = native_long(env, args.get(0))?;
    if count < 0 {
        return crate::array_packer::argument_error_bytes(env, b"negative string size (or size too big)");
    }
    let buffer = args.get(2);
    if count == 0 && !buffer.is_nil() {
        return Ok(buffer);
    }
    let offset = native_long(env, args.get(1))?;
    let buffer = if buffer.is_nil() { buffer } else { coerce_value(env, buffer, ValueConversion::String)? };
    let mut output = Bytes::new();
    output.extend(&alloc::vec![0; count as usize]);
    let result = crate::sys::pread_bytes(state_of(receiver).fileno, &mut output, offset);
    if result < 0 {
        return raise_errno(env, errno());
    }
    if result == 0 && count != 0 {
        return end_of_file(env);
    }
    if buffer.is_nil() {
        return crate::string_object::string_from_slice(&output[..result as usize], crate::string_object::utf8_encoding());
    }
    set_string_bytes(buffer, &output[..result as usize]);
    Ok(buffer)
}

// print, puts, putc, and << call `write` dynamically, as MRI does.
fn dynamic_write(env: crate::env::EnvRef, receiver: Value, value: Value) -> RubyResult<Value> {
    send_with_arguments(env, receiver, c"write", &[value])
}

fn io_append(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    dynamic_write(env, receiver, args.get(0))?;
    Ok(receiver)
}

fn io_print(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    if args.len() == 0 {
        let line = read_global(env, c"$_")?;
        dynamic_write(env, receiver, line)?;
    } else {
        let separator = read_global(env, c"$,")?;
        let mut index = 0;
        while index < args.len() {
            if index > 0 && !separator.is_nil() {
                dynamic_write(env, receiver, separator)?;
            }
            dynamic_write(env, receiver, args.get(index))?;
            index = index.wrapping_add(1);
        }
    }
    let record = read_global(env, c"$\\")?;
    if !record.is_nil() {
        dynamic_write(env, receiver, record)?;
    }
    Ok(Value::NIL)
}

// A String writes its first character; anything else writes its low byte.
fn io_putc(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let value = args.get(0);
    let character = if crate::object::is_string(value) {
        send_with_arguments(env, value, c"[]", &[Value::from_fixnum(0)])?
    } else {
        let code = native_long(env, value)?;
        send_with_arguments(env, Value::from_fixnum(code & 0xff), c"chr", &[])?
    };
    dynamic_write(env, receiver, character)?;
    Ok(value)
}

fn puts_string(env: crate::env::EnvRef, receiver: Value, string: Value) -> RubyResult<()> {
    dynamic_write(env, receiver, string)?;
    if with_string_bytes(string, |bytes| bytes.last() != Some(&b'\n')) {
        dynamic_write(env, receiver, crate::format_start(c"\n")?)?;
    }
    Ok(())
}

// `seen` holds the arrays being printed, so a recursive one prints [...].
fn puts_object(env: crate::env::EnvRef, receiver: Value, object: Value, seen: &mut alloc::vec::Vec<u64>) -> RubyResult<()> {
    if crate::object::is_string(object) {
        return puts_string(env, receiver, object);
    }
    if crate::object::is_array(object) || crate::responds_to(env, object, c"to_ary")? {
        let array = coerce_value(env, object, ValueConversion::Array)?;
        if seen.contains(&array.to_bits()) {
            return puts_string(env, receiver, crate::format_start(c"[...]")?);
        }
        seen.push(array.to_bits());
        let mut item = 0;
        while let Some(value) = Gc::<ArrayObject>::from_value(array).and_then(|handle| handle.get(item)) {
            puts_object(env, receiver, value, seen)?;
            item = item.wrapping_add(1);
        }
        seen.pop();
        return Ok(());
    }
    let string = send_with_arguments(env, object, c"to_s", &[])?;
    if crate::object::is_string(string) {
        return puts_string(env, receiver, string);
    }
    let kernel = top_level_constant(env, c"Kernel")?;
    let name = intern_method_name(c"to_s")?;
    let method = send_with_arguments(env, kernel, c"instance_method", &[name])?;
    let string = send_with_arguments(env, method, c"bind_call", &[object])?;
    puts_string(env, receiver, string)
}

fn io_puts(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    if args.len() == 0 {
        dynamic_write(env, receiver, crate::format_start(c"\n")?)?;
        return Ok(Value::NIL);
    }
    let mut seen = alloc::vec::Vec::new();
    let mut index = 0;
    while index < args.len() {
        puts_object(env, receiver, args.get(index), &mut seen)?;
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
        clear_string(Value::from_bits(state.read_buffer as u64));
    }
}

fn pending_length(receiver: Value) -> i64 {
    let state = state_of(receiver);
    if state.read_buffer.is_null() {
        return 0;
    }
    string_len(Value::from_bits(state.read_buffer as u64)) as i64
}

// An Integer, or :SET, :CUR, or :END.
fn whence_argument(env: crate::env::EnvRef, value: Value) -> RubyResult<c_int> {
    if let Some(number) = value.as_fixnum() {
        return Ok(number as c_int);
    }
    if crate::object::is_symbol(value) {
        let names = [(c"SET", SEEK_SET), (c"CUR", SEEK_CUR), (c"END", SEEK_END)];
        let mut index: usize = 0;
        while let Some(&(name, whence)) = names.get(index) {
            if intern_method_name(name)?.to_bits() == value.to_bits() {
                return Ok(whence);
            }
            index = index.wrapping_add(1);
        }
        return integer_error(env, c"TypeError", c"no implicit conversion of Symbol into Integer");
    }
    crate::value::conversion_error(env, value, c"Integer", crate::value::ConversionError::Implicit)?;
    Ok(SEEK_SET)
}

fn seek_to(env: crate::env::EnvRef, receiver: Value, amount: Value, whence: Option<Value>) -> RubyResult<i64> {
    open_state(env, receiver)?;
    let mut amount = native_long(env, amount)?;
    let whence = match whence {
        Some(value) => whence_argument(env, value)?,
        None => SEEK_SET,
    };
    if whence == SEEK_CUR {
        amount = amount.wrapping_sub(pending_length(receiver));
    }
    let result = crate::sys::lseek(state_of(receiver).fileno, amount, whence);
    if result < 0 {
        raise_errno(env, errno())?;
    }
    clear_pending(receiver);
    Ok(result)
}

fn current_position(env: crate::env::EnvRef, receiver: Value) -> RubyResult<i64> {
    let fd = open_state(env, receiver)?.fileno;
    let result = crate::sys::lseek(fd, 0, SEEK_CUR);
    if result < 0 {
        raise_errno(env, errno())?;
    }
    Ok(result.wrapping_sub(pending_length(receiver)))
}

fn io_seek(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let whence = if args.len() > 1 { Some(args.get(1)) } else { None };
    seek_to(env, receiver, args.get(0), whence)?;
    Ok(Value::from_fixnum(0))
}

fn io_sysseek(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    if !pending_is_empty(receiver) {
        return integer_error(env, c"IOError", c"sysseek for buffered IO");
    }
    let whence = if args.len() > 1 { Some(args.get(1)) } else { None };
    seek_to(env, receiver, args.get(0), whence)?;
    Ok(Value::from_fixnum(current_position(env, receiver)?))
}

fn io_tell(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    Ok(Value::from_fixnum(current_position(env, receiver)?))
}

fn io_set_pos(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    Ok(Value::from_fixnum(seek_to(env, receiver, args.get(0), None)?))
}

fn io_rewind(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    seek_to(env, receiver, Value::from_fixnum(0), None)?;
    state_of(receiver).lineno = 0;
    Ok(Value::from_fixnum(0))
}

fn io_stat(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    crate::file_object::descriptor_stat(env, fd)
}

rust_method!(nat_rust_io_seek, io_seek);
rust_method!(nat_rust_io_sysseek, io_sysseek);
rust_method!(nat_rust_io_tell, io_tell);
rust_method!(nat_rust_io_set_pos, io_set_pos);
rust_method!(nat_rust_io_rewind, io_rewind);
rust_method!(nat_rust_io_stat, io_stat);

const F_SETFD: c_int = 2;
const STDERR_FILENO: c_int = 2;

fn close_io(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = state_of(receiver);
    close_extension_stdio(state);
    if state.closed || !state.autoclose {
        return Ok(Value::NIL);
    }
    state.closed = true;
    if state.fileno >= 0 && state.fileno <= STDERR_FILENO {
        return Ok(Value::NIL);
    }
    // A thread blocked reading this descriptor must not keep using it.
    crate::thread_object::nat_rust_thread_wake_all();
    let result = if !state.fileptr.is_null() && state.pid > 0 {
        let result = unsafe { nat_pclose2(state.fileptr, state.pid) };
        crate::process_module::set_process_status(env, state.pid, result)?;
        result
    } else {
        crate::sys::close(state.fileno)
    };
    if result == -1 {
        raise_errno(env, errno())?;
    }
    state_of(receiver).fileno = -1;
    Ok(Value::NIL)
}

fn set_binmode(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = open_state(env, receiver)?;
    state.external_encoding = nat_rust_binary_encoding();
    state.internal_encoding = core::ptr::null_mut();
    Ok(receiver)
}

fn set_close_on_exec(env: crate::env::EnvRef, receiver: Value, value: Value) -> RubyResult<Value> {
    let fd = open_state(env, receiver)?.fileno;
    let flags = crate::sys::fcntl(fd, F_GETFD, 0);
    if flags < 0 {
        raise_errno(env, errno())?;
    }
    let wanted = if value.is_truthy() { flags | FD_CLOEXEC } else { flags & !FD_CLOEXEC };
    if crate::sys::fcntl(fd, F_SETFD, wanted) < 0 {
        raise_errno(env, errno())?;
    }
    Ok(value)
}

fn set_autoclose(env: crate::env::EnvRef, receiver: Value, value: Value) -> RubyResult<Value> {
    open_state(env, receiver)?.autoclose = value.is_truthy();
    Ok(value)
}

fn set_nonblock(env: crate::env::EnvRef, receiver: Value, enable: bool) -> RubyResult<Value> {
    let fd = state_of(receiver).fileno;
    let flags = crate::sys::fcntl(fd, F_GETFL, 0);
    if flags < 0 {
        raise_errno(env, errno())?;
    }
    let wanted = if enable { flags | O_NONBLOCK } else { flags & !O_NONBLOCK };
    if wanted != flags && crate::sys::fcntl(fd, F_SETFL, wanted) < 0 {
        raise_errno(env, errno())?;
    }
    Ok(Value::NIL)
}

// The IO itself, the result of a to_io conversion, or nil.
fn try_convert(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if crate::object::is_io(value) {
        return Ok(value);
    }
    if !crate::responds_to(env, value, c"to_io")? {
        return Ok(Value::NIL);
    }
    let io = send_with_arguments(env, value, c"to_io", &[])?;
    if crate::object::is_io(io) {
        return Ok(io);
    }
    crate::value::conversion_error(env, value, c"IO", crate::value::ConversionError::BadResult(c"to_io", io))
}

rust_method!(nat_rust_io_close, |env, receiver, _, _, _| close_io(env, receiver));
rust_method!(nat_rust_io_closed, |_, receiver, _, _, _| Ok(Value::from_bool(state_of(receiver).closed)));
pub(crate) fn open_descriptor(env: crate::env::EnvRef, receiver: Value) -> RubyResult<c_int> {
    Ok(open_state(env, receiver)?.fileno)
}

rust_method!(nat_rust_io_fileno, |env, receiver, _, _, _| Ok(Value::from_fixnum(open_descriptor(env, receiver)? as i64)));
rust_method!(nat_rust_io_to_io, |_, receiver, _, _, _| Ok(receiver));
rust_method!(nat_rust_io_path, |env, receiver, _, _, _| {
    let path = state_of(receiver).path;
    if path.is_null() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, Value::from_bits(path as u64), c"dup", &[])
});
rust_method!(nat_rust_io_binmode, |env, receiver, _, _, _| set_binmode(env, receiver));
rust_method!(nat_rust_io_set_close_on_exec, |env, receiver, args, _, _| set_close_on_exec(env, receiver, args.get(0)));
rust_method!(nat_rust_io_set_autoclose, |env, receiver, args, _, _| set_autoclose(env, receiver, args.get(0)));
rust_method!(nat_rust_io_try_convert, |env, _, args, _, _| try_convert(env, args.get(0)));

// Entry points for C++ code that still calls these IoObject operations.
macro_rules! io_operation {
    ($export:ident, |$env:ident, $receiver:ident, $value:ident| $body:expr) => {
        /// # Safety
        ///
        /// The environment and IO are live. Both outcome slots are writable.
        #[no_mangle]
        pub(crate) unsafe extern "C" fn $export($env: crate::env::EnvRef, $receiver: Value, $value: Value, payload: &mut u64) -> Status {
            crate::write_value_outcome($body, payload)
        }
    };
}

io_operation!(nat_rust_io_close_operation, |env, receiver, _value| close_io(env, receiver));
io_operation!(nat_rust_io_binmode_operation, |env, receiver, _value| set_binmode(env, receiver));
io_operation!(nat_rust_io_close_on_exec_operation, |env, receiver, value| set_close_on_exec(env, receiver, value));
io_operation!(nat_rust_io_autoclose_operation, |env, receiver, value| set_autoclose(env, receiver, value));
io_operation!(nat_rust_io_nonblock_operation, |env, receiver, value| set_nonblock(env, receiver, value.is_truthy()));
io_operation!(nat_rust_io_try_convert_operation, |env, _receiver, value| try_convert(env, value));

fn encoding_class(env: crate::env::EnvRef) -> RubyResult<Value> {
    top_level_constant(env, c"Encoding")
}

fn encoding_value(encoding: *mut c_void) -> Value {
    if encoding.is_null() {
        Value::NIL
    } else {
        Value::from_bits(encoding as u64)
    }
}

fn find_encoding(env: crate::env::EnvRef, value: Value) -> RubyResult<*mut c_void> {
    if crate::object::is_encoding(value) {
        return Ok(value.to_bits() as *mut c_void);
    }
    let name = coerce_value(env, value, ValueConversion::String)?;
    let encoding = send_with_arguments(env, encoding_class(env)?, c"find", &[name])?;
    Ok(encoding.to_bits() as *mut c_void)
}

// IO#set_encoding(external, internal). Passing nil alone resets to the
// default encodings, and "ext:int" names both.
pub(crate) fn set_encoding(
    env: crate::env::EnvRef,
    receiver: Value,
    external: Option<Value>,
    internal: Option<Value>,
) -> RubyResult<Value> {
    let mut external_value = external.unwrap_or(Value::NIL);
    let mut internal_value = internal.unwrap_or(Value::NIL);
    if external.is_some() && external_value.is_nil() && internal_value.is_nil() {
        let class = encoding_class(env)?;
        let default_internal = send_with_arguments(env, class, c"default_internal", &[])?;
        let default_external = send_with_arguments(env, class, c"default_external", &[])?;
        let binary = nat_rust_binary_encoding();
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
        && (crate::object::is_string(external_value) || crate::responds_to(env, external_value, c"to_str")?)
    {
        external_value = coerce_value(env, external_value, ValueConversion::String)?;
        let colon = crate::format_start(c":")?;
        if send_with_arguments(env, external_value, c"include?", &[colon])?.is_truthy() {
            let parts = send_with_arguments(env, external_value, c"split", &[colon])?;
            external_value = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(0)])?;
            internal_value = send_with_arguments(env, parts, c"[]", &[Value::from_fixnum(1)])?;
        }
    }
    let new_external = if external_value.is_nil() { core::ptr::null_mut() } else { find_encoding(env, external_value)? };
    let mut new_internal = if internal_value.is_nil() { core::ptr::null_mut() } else { find_encoding(env, internal_value)? };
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
fn external_encoding(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = state_of(receiver);
    if !state.internal_encoding.is_null() || state.fmode & FMODE_WRITABLE != 0 || !state.external_encoding.is_null() {
        return Ok(encoding_value(state.external_encoding));
    }
    send_with_arguments(env, encoding_class(env)?, c"default_external", &[])
}

rust_method!(nat_rust_io_external_encoding, |env, receiver, _, _, _| external_encoding(env, receiver));
rust_method!(nat_rust_io_internal_encoding, |_, receiver, _, _, _| Ok(encoding_value(state_of(receiver).internal_encoding)));
rust_method!(nat_rust_io_set_encoding, |env, receiver, args, _, _| {
    let internal = if args.len() > 1 { Some(args.get(1)) } else { None };
    set_encoding(env, receiver, Some(args.get(0)), internal)
});

const FD_CLOEXEC_FLAG: c_int = FD_CLOEXEC;
pub(crate) const EINVAL: c_int = 22;

pub(crate) fn readable_flags(flags: c_int) -> bool {
    flags & O_ACCMODE != O_WRONLY
}

pub(crate) fn writable_flags(flags: c_int) -> bool {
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

fn warn_message(env: crate::env::EnvRef, message: Value) -> RubyResult<()> {
    crate::errors::nat_rust_env_warn_message(env, message).map(|_| ())
}

// IO.new(fd, mode = nil, **options).
fn io_initialize(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    block: crate::Block<'_>,
) -> RubyResult<Value> {
    let mut options = crate::ioutil::empty_options();
    let kwargs = keywords.get(0).unwrap_or(Value::NIL);
    crate::ioutil::parse_open_options(env, args.get(1), kwargs, &mut options)?;
    initialize_descriptor(env, receiver, args.get(0), &options)?;
    if !block.is_null() {
        let class = send_with_arguments(env, receiver, c"class", &[])?;
        let name = send_with_arguments(env, class, c"inspect", &[])?;
        let message = send_with_arguments(env, name, c"+", &[crate::format_start(c"::new() does not take block; use ")?])?;
        send_with_arguments(env, message, c"<<", &[name])?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c"::open() instead")?])?;
        warn_message(env, message)?;
    }
    Ok(Value::NIL)
}

pub(crate) fn initialize_descriptor(
    env: crate::env::EnvRef,
    receiver: Value,
    descriptor: Value,
    options: &crate::ioutil::OpenOptions,
) -> RubyResult<()> {
    let fd = native_int(env, descriptor)? as c_int;
    let actual = crate::sys::fcntl(fd, F_GETFL, 0);
    if actual < 0 {
        return raise_errno(env, errno()).map(|_| ());
    }
    if options.has_mode
        && ((readable_flags(options.flags) && !readable_flags(actual)) || (writable_flags(options.flags) && !writable_flags(actual)))
    {
        return raise_errno(env, EINVAL).map(|_| ());
    }
    let state = state_of(receiver);
    state.fileno = fd;
    state.fmode = fmode_from_flags(if options.has_mode { options.flags } else { actual });
    let (external, internal) = (encoding_value(options.external_encoding), encoding_value(options.internal_encoding));
    set_encoding(env, receiver, Some(external), Some(internal))?;
    let state = state_of(receiver);
    state.autoclose = options.autoclose;
    state.path = options.path;
    Ok(())
}

fn io_dup(env: crate::env::EnvRef, receiver: Value, _: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let original = open_state(env, receiver)?;
    let (fd, external, internal) = (original.fileno, original.external_encoding, original.internal_encoding);
    let copy = crate::sys::dup(fd);
    if copy < 0 {
        return raise_errno(env, errno());
    }
    let class = send_with_arguments(env, receiver, c"class", &[])?;
    let io = send_with_arguments(env, class, c"new", &[Value::from_fixnum(copy as i64)])?;
    set_close_on_exec(env, io, Value::from_bool(true))?;
    set_autoclose(env, io, Value::from_bool(true))?;
    let duplicate = state_of(io);
    duplicate.external_encoding = external;
    duplicate.internal_encoding = internal;
    Ok(io)
}

// Runs the block with `value`, then closes each IO even if the block exits.
fn yield_then_close(env: crate::env::EnvRef, block: crate::Block<'_>, value: Value, ios: &[Value]) -> RubyResult<Value> {
    let result = block.run(&[value]);
    let mut index: usize = 0;
    while let Some(&io) = ios.get(index) {
        let closed = send_with_arguments(env, io, c"close", &[]);
        if result.is_ok() {
            closed?;
        }
        index = index.wrapping_add(1);
    }
    result
}

fn new_without_new(env: crate::env::EnvRef, class: Value, fd: c_int) -> RubyResult<Value> {
    let io = send_with_arguments(env, class, c"allocate", &[])?;
    let initialize = intern_method_name(c"initialize")?;
    send_with_arguments(env, io, c"__send__", &[initialize, Value::from_fixnum(fd as i64)])?;
    Ok(io)
}

// IO.pipe(external = nil, internal = nil). Both ends are close-on-exec and
// nonblocking; blocking reads wait in select_read.
fn io_pipe(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    let descriptors = {
        // Keep spawn from inheriting either end before close-on-exec is set.
        let _lock = crate::gc::GcLock::new();
        crate::sys::pipe().inspect(|descriptors| {
            for fd in descriptors {
                crate::sys::fcntl(*fd, F_SETFD, FD_CLOEXEC_FLAG);
                crate::sys::fcntl(*fd, F_SETFL, crate::sys::fcntl(*fd, F_GETFL, 0) | O_NONBLOCK);
            }
        })
    };
    let Some(descriptors) = descriptors else {
        return raise_errno(env, errno());
    };
    // MRI doesn't go through IO.new, so an overridden `new` isn't called.
    let read_end = new_without_new(env, receiver, descriptors[0])?;
    let write_end = new_without_new(env, receiver, descriptors[1])?;
    let external = if args.len() > 0 { Some(args.get(0)) } else { None };
    let internal = if args.len() > 1 { Some(args.get(1)) } else { None };
    if external.is_some() {
        set_encoding(env, read_end, external, internal)?;
    }
    let pipes = crate::array_object::array_pair(read_end, write_end)?;
    if block.is_null() {
        return Ok(pipes);
    }
    yield_then_close(env, block, pipes, &[read_end, write_end])
}

fn popen_merge_stderr(env: crate::env::EnvRef, options: Value) -> RubyResult<bool> {
    if crate::hash_object::hash_len(options) == 0 {
        return Ok(false);
    }
    let err = send_with_arguments(env, options, c"[]", &[intern_method_name(c"err")?])?;
    if let Some(redirect) = Gc::<ArrayObject>::from_value(err) {
        if crate::hash_object::hash_len(options) == 1
            && redirect.len() == 2
            && redirect.get(0).map(Value::to_bits) == Some(intern_method_name(c"child")?.to_bits())
            && redirect.get(1).map(Value::to_bits) == Some(intern_method_name(c"out")?.to_bits())
        {
            return Ok(true);
        }
    }
    integer_error(env, c"NotImplementedError", c"IO.popen with keyword arguments is not yet supported")
}

// IO.popen(command, mode = "r", options = {}).
fn io_popen(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, keywords: Keywords, block: crate::Block<'_>) -> RubyResult<Value> {
    let positional_options = args.len() > 1 && crate::object::type_of(args.get(args.len() - 1)) == crate::object::HASH;
    let argc = args.len() - usize::from(positional_options);
    let options = keywords.get(0).or_else(|| positional_options.then(|| args.get(argc)));
    let merge_stderr = if let Some(options) = options { popen_merge_stderr(env, options)? } else { false };
    if merge_stderr && matches!(crate::object::type_of(args.get(0)), crate::object::HASH | crate::object::ARRAY) {
        return integer_error(env, c"NotImplementedError", c"IO.popen with keyword arguments is not yet supported");
    }
    if argc > 2 {
        return integer_error(env, c"NotImplementedError", c"IO.popen with env is not yet supported");
    }
    let command = coerce_value(env, args.get(0), ValueConversion::String)?;
    if with_string_bytes(command, |bytes| bytes.first() == Some(&b'-')) {
        return integer_error(env, c"NotImplementedError", c"IO.popen with \"-\" to fork is not yet supported");
    }
    let mode = if argc > 1 { coerce_value(env, args.get(1), ValueConversion::String)? } else { crate::format_start(c"r")? };
    let mut pid: c_int = -1;
    let mode = path_c_string(mode);
    let fileptr = crate::process_module::popen(env, command, &mode, merge_stderr, &mut pid)?;
    let fd = unsafe { fileno(fileptr) };
    let io = send_with_arguments(env, receiver, c"new", &[Value::from_fixnum(fd as i64)])?;
    let state = state_of(io);
    state.fileptr = fileptr;
    state.pid = pid;
    if block.is_null() {
        return Ok(io);
    }
    yield_then_close(env, block, io, &[io])
}

rust_method!(nat_rust_io_initialize, io_initialize);
rust_method!(nat_rust_io_dup, io_dup);
rust_method!(nat_rust_io_pipe, io_pipe);
rust_method!(nat_rust_io_popen, io_popen);

// Used by Socket to configure new descriptors.
rust_call!(nat_rust_io_set_nonblock, |env, receiver, args| {
    open_state(env, receiver)?;
    set_nonblock(env, receiver, args.get(0).is_truthy())?;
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
        crate::thread_object::nat_rust_thread_set_sleeping(true);
        Self
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        crate::thread_object::nat_rust_thread_set_sleeping(false);
    }
}

// Clears the wake pipe and runs this thread's pending :on_blocking
// interrupts, which can raise or kill it.
fn deliver_interrupts(env: crate::env::EnvRef, wake: c_int) -> RubyResult<()> {
    let mut buffer = [0u8; 64];
    while crate::sys::read_bytes(wake, &mut buffer) > 0 {}
    crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking).map(|_| ())
}

fn select_wake_pipe(env: crate::env::EnvRef) -> RubyResult<c_int> {
    let wake = crate::thread_object::io_wake_pipe(env)?;
    if wake as usize >= core::mem::size_of::<FdSet>() * 8 {
        return integer_error(env, c"IOError", c"descriptor too large for select");
    }
    // A raise may have been queued before this thread created its pipe.
    crate::thread_object::nat_rust_thread_deliver_pending(env, crate::thread_object::Checkpoint::Blocking)?;
    Ok(wake)
}

// Waits until the descriptor is readable. The thread wake pipe stays in the
// set so another thread can interrupt the wait.
fn select_read(env: crate::env::EnvRef, receiver: Value) -> RubyResult<()> {
    let wake = select_wake_pipe(env)?;
    loop {
        let state = state_of(receiver);
        if state.closed {
            return integer_error(env, c"IOError", c"closed stream");
        }
        let fd = state.fileno;
        let mut read_set = FdSet::new();
        if fd as usize >= core::mem::size_of::<FdSet>() * 8 {
            return integer_error(env, c"IOError", c"descriptor too large for select");
        }
        read_set.insert(fd);
        read_set.insert(wake);
        let count = fd.max(wake).wrapping_add(1);
        let result = unsafe { select(count, &mut read_set, core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut()) };
        if result == -1 {
            let code = errno();
            if code == EINTR {
                continue;
            }
            // macOS reports EBADF when the descriptor is closed while selecting.
            if code == EBADF && state_of(receiver).closed {
                return integer_error(env, c"IOError", c"closed stream");
            }
            return raise_errno(env, code).map(|_| ());
        }
        if read_set.contains(wake) {
            deliver_interrupts(env, wake)?;
            if state_of(receiver).closed {
                return integer_error(env, c"IOError", c"closed stream");
            }
        }
        if read_set.contains(fd) {
            return Ok(());
        }
    }
}

extern "C" {
    fn nat_cext_poll_io(fd: c_int, wake: c_int, writable: bool) -> c_int;
}

pub(crate) fn c_api_wait_descriptor(env: crate::env::EnvRef, fd: c_int, writable: bool) -> RubyResult<Value> {
    if fd < 0 {
        return raise_errno(env, EBADF);
    }
    let wake = crate::thread_object::io_wake_pipe(env)?;
    let _sleeping = Sleeping::start();
    deliver_interrupts(env, wake)?;
    loop {
        let status = unsafe { nat_cext_poll_io(fd, wake, writable) };
        if status < 0 {
            let code = errno();
            if code == EINTR {
                deliver_interrupts(env, wake)?;
                continue;
            }
            return raise_errno(env, code);
        }
        if status & 2 != 0 {
            deliver_interrupts(env, wake)?;
        }
        if status & 1 != 0 {
            return Ok(Value::from_bool(true));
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
        crate::sys::fcntl(self.fd, F_SETFL, self.flags);
    }
}

// Reads without blocking the whole process: the descriptor is made
// nonblocking and the thread waits in select_read, where thread interrupts
// still arrive. A plain select-then-read would hang on a listening socket
// that never becomes readable, hiding the ENOTCONN read reports at once.
fn blocking_read(env: crate::env::EnvRef, receiver: Value, buffer: *mut u8, count: usize) -> RubyResult<Result<usize, c_int>> {
    let _sleeping = Sleeping::start();
    let fd = state_of(receiver).fileno;
    let flags = crate::sys::fcntl(fd, F_GETFL, 0);
    let _restore = if flags != -1 && flags & O_NONBLOCK == 0 {
        crate::sys::fcntl(fd, F_SETFL, flags | O_NONBLOCK);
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
        // A concurrent close can beat the first read, before select_read
        // has a chance to observe the close notification.
        if code == EBADF {
            check_open(env, state_of(receiver))?;
        }
        if code != EAGAIN && code != EINTR {
            return Ok(Err(code));
        }
        select_read(env, receiver)?;
    }
}

fn io_array(env: crate::env::EnvRef, value: Value) -> RubyResult<Value> {
    if value.is_nil() {
        return Ok(Gc::<ArrayObject>::create(0)?.1);
    }
    coerce_value(env, value, ValueConversion::Array)
}

fn each_io(array: Value, mut visit: impl FnMut(Value) -> RubyResult<()>) -> RubyResult<()> {
    let mut index = 0;
    while let Some(io) = Gc::<ArrayObject>::from_value(array).and_then(|handle| handle.get(index)) {
        visit(io)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn descriptor_of(env: crate::env::EnvRef, io: Value) -> RubyResult<c_int> {
    let io = coerce_value(env, io, ValueConversion::Io)?;
    Ok(state_of(io).fileno)
}

fn fill_set(env: crate::env::EnvRef, array: Value, set: &mut FdSet, count: &mut c_int) -> RubyResult<()> {
    each_io(array, |io| {
        let fd = descriptor_of(env, io)?;
        if fd as usize >= core::mem::size_of::<FdSet>() * 8 {
            return integer_error(env, c"IOError", c"descriptor too large for select");
        }
        set.insert(fd);
        *count = (*count).max(fd.wrapping_add(1));
        Ok(())
    })
}

fn any_closed(array: Value) -> bool {
    let mut closed = false;
    let _ = each_io(array, |io| {
        if crate::object::is_io(io) && state_of(io).closed {
            closed = true;
        }
        Ok(())
    });
    closed
}

fn ready_ios(env: crate::env::EnvRef, array: Value, set: &FdSet) -> RubyResult<Value> {
    let (_, ready) = Gc::<ArrayObject>::create(0)?;
    each_io(array, |io| {
        if set.contains(descriptor_of(env, io)?) {
            send_with_arguments(env, ready, c"<<", &[io])?;
        }
        Ok(())
    })?;
    Ok(ready)
}

// IO.select(read, write = nil, error = nil, timeout = nil).
fn select_ios(env: crate::env::EnvRef, read_ios: Value, write_ios: Value, error_ios: Value, timeout: Value) -> RubyResult<Value> {
    let deadline = if timeout.is_nil() {
        None
    } else {
        let seconds = crate::numeric_double(env, coerce_value(env, timeout, ValueConversion::Float)?)?;
        if seconds < 0.0 {
            return integer_error(env, c"ArgumentError", c"time interval must not be negative");
        }
        if seconds.is_nan() {
            return integer_error(env, c"RangeError", c"NaN out of Time range");
        }
        seconds.is_finite().then(|| crate::thread_object::Deadline::new(seconds))
    };
    let (read_ios, write_ios, error_ios) = (io_array(env, read_ios)?, io_array(env, write_ios)?, io_array(env, error_ios)?);
    let wake = select_wake_pipe(env)?;
    let _sleeping = Sleeping::start();
    let (mut read_set, mut write_set, mut error_set);
    loop {
        let mut count: c_int = 0;
        read_set = FdSet::new();
        write_set = FdSet::new();
        error_set = FdSet::new();
        fill_set(env, read_ios, &mut read_set, &mut count)?;
        fill_set(env, write_ios, &mut write_set, &mut count)?;
        fill_set(env, error_ios, &mut error_set, &mut count)?;
        read_set.insert(wake);
        count = count.max(wake.wrapping_add(1));
        // On some platforms select leaves the timeout unchanged. Unrelated
        // closes and interrupts must not restart the original wait.
        let mut wait;
        let wait_pointer = if let Some(deadline) = &deadline {
            let remaining = deadline.remaining().max(0.0);
            let seconds = remaining as i64;
            wait = Timeout { seconds, microseconds: ((remaining - seconds as f64) * 1_000_000.0) as core::ffi::c_long };
            &mut wait as *mut Timeout
        } else {
            core::ptr::null_mut()
        };
        let result = unsafe { select(count, &mut read_set, &mut write_set, &mut error_set, wait_pointer) };
        if result == -1 {
            let code = errno();
            if code == EINTR {
                continue;
            }
            return raise_errno(env, code);
        }
        if result > 0 && read_set.contains(wake) {
            deliver_interrupts(env, wake)?;
            if any_closed(read_ios) || any_closed(write_ios) || any_closed(error_ios) {
                return integer_error(env, c"IOError", c"closed stream");
            }
            if result > 1 {
                break;
            }
            if deadline.as_ref().is_some_and(|d| d.remaining() <= 0.0) {
                return Ok(Value::NIL);
            }
            continue;
        }
        if result == 0 {
            return Ok(Value::NIL);
        }
        break;
    }
    let readable = ready_ios(env, read_ios, &read_set)?;
    let writable = ready_ios(env, write_ios, &write_set)?;
    let errored = ready_ios(env, error_ios, &error_set)?;
    let (_, result) = Gc::<ArrayObject>::create(3)?;
    send_with_arguments(env, result, c"<<", &[readable])?;
    send_with_arguments(env, result, c"<<", &[writable])?;
    send_with_arguments(env, result, c"<<", &[errored])?;
    Ok(result)
}

const WAIT_READABLE: i64 = 1;
const WAIT_WRITABLE: i64 = 4;

fn is_numeric(env: crate::env::EnvRef, value: Value) -> RubyResult<bool> {
    let numeric = top_level_constant(env, c"Numeric")?;
    Ok(send_with_arguments(env, value, c"is_a?", &[numeric])?.is_truthy())
}

// IO#wait(events, timeout), or IO#wait(timeout = nil, *modes) which
// returns self.
fn wait_io(env: crate::env::EnvRef, receiver: Value, args: MethodArgs) -> RubyResult<Value> {
    open_state(env, receiver)?;
    let mut events: i64 = 0;
    let mut timeout = Value::NIL;
    let mut return_self = false;
    if args.len() == 2 && crate::object::is_integer(args.get(0)) && is_numeric(env, args.get(1))? {
        events = native_long(env, args.get(0))?;
        timeout = args.get(1);
        if events <= 0 {
            return integer_error(env, c"ArgumentError", c"Events must be positive integer!");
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
            if is_numeric(env, value)? {
                if !timeout.is_nil() {
                    return integer_error(env, c"ArgumentError", c"timeout given more than once");
                }
                timeout = value;
                continue;
            }
            if !crate::object::is_symbol(value) {
                return integer_error(env, c"ArgumentError", c"invalid input in IO#wait");
            }
            let mut matched = None;
            let mut mode: usize = 0;
            while let Some(&(name, bits)) = modes.get(mode) {
                if intern_method_name(name)?.to_bits() == value.to_bits() {
                    matched = Some(bits);
                    break;
                }
                mode = mode.wrapping_add(1);
            }
            match matched {
                Some(bits) => events |= bits,
                None => {
                    let message = crate::format_start(c"unsupported mode: ")?;
                    send_with_arguments(env, message, c"<<", &[send_with_arguments(env, value, c"to_s", &[])?])?;
                    let class = top_level_constant(env, c"ArgumentError")?;
                    let exception = send_with_arguments(env, class, c"new", &[message])?;
                    return crate::env::raise_exception(env, exception);
                }
            }
        }
        if events == 0 {
            events = WAIT_READABLE;
        }
    }
    let empty = || Gc::<ArrayObject>::create(0).map(|(_, array)| array);
    let read_ios = empty()?;
    if events & WAIT_READABLE != 0 {
        send_with_arguments(env, read_ios, c"<<", &[receiver])?;
    }
    let write_ios = empty()?;
    if events & WAIT_WRITABLE != 0 {
        send_with_arguments(env, write_ios, c"<<", &[receiver])?;
    }
    let selected = select_ios(env, read_ios, write_ios, Value::NIL, timeout)?;
    let mut result: i64 = 0;
    if !selected.is_nil() {
        let ready = |index: i64| -> RubyResult<bool> {
            let list = send_with_arguments(env, selected, c"[]", &[Value::from_fixnum(index)])?;
            Ok(!send_with_arguments(env, list, c"empty?", &[])?.is_truthy())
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

rust_method!(nat_rust_io_select, |env, _, args, _, _| select_ios(env, args.get(0), args.get(1), args.get(2), args.get(3)));
rust_method!(nat_rust_io_wait, |env, receiver, args, _, _| wait_io(env, receiver, args));
rust_method!(nat_rust_io_wait_readable, |env, receiver, args, _, _| {
    open_state(env, receiver)?;
    if pending_length(receiver) > 0 {
        return Ok(Value::from_bool(true));
    }
    let (_, read_ios) = Gc::<ArrayObject>::create(1)?;
    send_with_arguments(env, read_ios, c"<<", &[receiver])?;
    let selected = select_ios(env, read_ios, Value::NIL, Value::NIL, args.get(0))?;
    Ok(if selected.is_nil() { Value::NIL } else { receiver })
});
rust_method!(nat_rust_io_wait_writable, |env, receiver, args, _, _| {
    open_state(env, receiver)?;
    let (_, write_ios) = Gc::<ArrayObject>::create(1)?;
    send_with_arguments(env, write_ios, c"<<", &[receiver])?;
    let selected = select_ios(env, Value::NIL, write_ios, Value::NIL, args.get(0))?;
    Ok(if selected.is_nil() { Value::NIL } else { receiver })
});

const O_CREAT_FLAG: c_int = crate::ioutil::CREATE;
const O_TRUNC_FLAG: c_int = crate::ioutil::TRUNCATE;

fn path_c_string(path: Value) -> Bytes {
    let mut copy = Bytes::new();
    copy.extend(&string_bytes(path));
    copy.push(0);
    copy
}

// IO#reopen(path, mode = nil): reopens this stream's descriptor on a file.
fn reopen_path(env: crate::env::EnvRef, receiver: Value, path: Value, mode: Option<Value>) -> RubyResult<Value> {
    let path = crate::dir_object::path_argument(env, path)?;
    let state = state_of(receiver);
    let was_open = state.fileno >= 0 && !state.closed;
    let flags = if let Some(mode) = mode {
        let mut options = crate::ioutil::empty_options();
        crate::ioutil::parse_open_options(env, mode, Value::NIL, &mut options)?;
        options.flags
    } else if was_open {
        // fcntl doesn't report the open-time O_CREAT and O_TRUNC, so add them
        // back as MRI's rb_io_fmode_oflags does.
        let mut flags = crate::sys::fcntl(state.fileno, F_GETFL, 0);
        if flags < 0 {
            return raise_errno(env, errno());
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
    let new_fd = unsafe { open(file.as_ptr().cast(), flags, 0o666 as core::ffi::c_uint) };
    if new_fd < 0 {
        return raise_errno(env, errno());
    }
    let state = state_of(receiver);
    if was_open {
        if crate::sys::dup2(new_fd, state.fileno) < 0 {
            let code = errno();
            crate::sys::close(new_fd);
            return raise_errno(env, code);
        }
        crate::sys::close(new_fd);
    } else {
        state.fileno = new_fd;
    }
    close_extension_stdio(state);
    state.closed = false;
    clear_pending(receiver);
    let state = state_of(receiver);
    state.fmode = fmode_from_flags(flags);
    state.path = path.to_bits() as *mut c_void;
    // dup2 clears FD_CLOEXEC, and reopen always sets it on non-standard
    // streams.
    if state.fileno > STDERR_FILENO {
        set_close_on_exec(env, receiver, Value::from_bool(true))?;
    }
    Ok(receiver)
}

// IO#reopen(other_io): shares another stream's descriptor and class.
fn reopen_io(env: crate::env::EnvRef, receiver: Value, other: Value) -> RubyResult<Value> {
    let other = try_convert(env, other)?;
    if other.to_bits() == receiver.to_bits() {
        return Ok(receiver);
    }
    if state_of(other).closed || state_of(receiver).closed {
        return integer_error(env, c"IOError", c"closed stream");
    }
    // The other stream's visible position is its descriptor position less
    // what it has read ahead. Pipes and sockets can't seek, so lseek fails
    // and the position is left alone, as in MRI.
    let mut position: i64 = -1;
    if state_of(other).fmode & FMODE_READABLE != 0 {
        position = crate::sys::lseek(state_of(other).fileno, 0, SEEK_CUR);
        if position >= 0 {
            position = position.wrapping_sub(pending_length(other));
        }
    }
    state_of(receiver).fmode = state_of(other).fmode;
    crate::object::adopt_class(receiver, other);
    if !state_of(other).path.is_null() {
        state_of(receiver).path = state_of(other).path;
    }
    let (fd, other_fd) = (state_of(receiver).fileno, state_of(other).fileno);
    if fd != other_fd {
        if crate::sys::dup2(other_fd, fd) < 0 {
            return raise_errno(env, errno());
        }
        close_extension_stdio(state_of(receiver));
        if fd > STDERR_FILENO {
            set_close_on_exec(env, receiver, Value::from_bool(true))?;
        }
        if position >= 0 {
            if crate::sys::lseek(fd, position, SEEK_SET) < 0 {
                return raise_errno(env, errno());
            }
            clear_pending(receiver);
            clear_pending(other);
        }
    }
    Ok(receiver)
}

fn io_reopen(env: crate::env::EnvRef, receiver: Value, args: MethodArgs, _: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let first = args.get(0);
    if args.len() > 1 || !(crate::object::is_io(first) || crate::responds_to(env, first, c"to_io")?) {
        let mode = if args.len() > 1 { Some(args.get(1)) } else { None };
        return reopen_path(env, receiver, first, mode);
    }
    reopen_io(env, receiver, first)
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

#[repr(C)]
struct IoObject {
    base: crate::object::RObject,
    state: IoState,
}

const _: () = assert!(core::mem::offset_of!(IoObject, state) == 48);
const IO_SIZE: usize = core::mem::size_of::<IoObject>();

fn io_state(io: Value) -> *mut IoState {
    (io.to_bits() as *const u8).wrapping_add(core::mem::offset_of!(IoObject, state)) as *mut IoState
}

fn allocate_io(klass: *mut c_void, kind: c_int, fileno: c_int, fmode: c_int) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, kind, IO_SIZE)?;
    let io = Value::from_bits(cell as u64);
    let state = IoState {
        external_encoding: core::ptr::null_mut(),
        internal_encoding: core::ptr::null_mut(),
        path: core::ptr::null_mut(),
        read_buffer: core::ptr::null_mut(),
        fileptr: core::ptr::null_mut(),
        extension_stdio: core::ptr::null_mut(),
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
pub(crate) fn construct_io(klass: Value) -> RubyResult<Value> {
    allocate_io(klass.to_bits() as *mut c_void, crate::object::IO, -1, 0)
}

/// File.allocate.
pub(crate) fn construct_file(klass: Value) -> RubyResult<Value> {
    allocate_io(klass.to_bits() as *mut c_void, crate::object::FILE, -1, 0)
}

/// An IO for a standard stream, for startup.
pub(crate) fn nat_rust_new_standard_io(fileno: c_int, fmode: c_int) -> Value {
    let klass = crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Io);
    match allocate_io(klass, crate::object::IO, fileno, fmode) {
        Ok(io) => io,
        Err(_) => crate::abort(),
    }
}

/// # Safety
///
/// `object` is a live IO cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let state = state_of(Value::from_bits(object as u64));
    let children = [state.external_encoding, state.internal_encoding, state.path, state.read_buffer];
    let mut index = 0;
    while let Some(&child) = children.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(child as u64)) };
        index = index.wrapping_add(1);
    }
}

// Closes the descriptor of a collected IO unless it's a standard stream or
// autoclose is off.
pub(crate) fn drop_payload(object: *mut c_void) {
    let state = state_of(Value::from_bits(object as u64));
    close_extension_stdio(state);
    if state.fileno >= 0 && state.fileno <= STDERR_FILENO {
        return;
    }
    if state.autoclose && !state.closed && state.fileno != -1 {
        crate::sys::close(state.fileno);
        state.closed = true;
        state.fileno = -1;
    }
}
