// IO mode string parsing.

#[cfg(target_os = "macos")]
mod open_flags {
    pub(crate) const CREATE: i32 = 0x200;
    pub(crate) const TRUNCATE: i32 = 0x400;
    pub(super) const APPEND: i32 = 0x8;
}

#[cfg(not(target_os = "macos"))]
mod open_flags {
    pub(crate) const CREATE: i32 = 0x40;
    pub(crate) const TRUNCATE: i32 = 0x200;
    pub(super) const APPEND: i32 = 0x400;
}

pub(crate) use open_flags::{CREATE, TRUNCATE};

const READ_ONLY: i32 = 0;
const WRITE_ONLY: i32 = 1;
const READ_WRITE: i32 = 2;

#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum ReadMode {
    None,
    Binary,
    Text,
}

#[repr(C)]
pub(crate) struct AccessMode {
    flags: i32,
    read_mode: ReadMode,
    // Byte ranges of the external and internal encoding names after the
    // first and second colons. A zero length means the name is absent.
    external_start: usize,
    external_length: usize,
    internal_start: usize,
    internal_length: usize,
    has_external: bool,
    has_internal: bool,
}

fn byte(bytes: *const u8, index: usize) -> u8 {
    unsafe { bytes.wrapping_add(index).read() }
}

// Parses "r", "w+", "rb", "r+t:UTF-8:EUC-JP" and similar. Returns false
// for an invalid access mode.
fn parse(bytes: *const u8, length: usize, mode: &mut AccessMode) -> bool {
    let mut end: usize = 0;
    while end < length && byte(bytes, end) != b':' {
        end = end.wrapping_add(1);
    }
    if end < length {
        let start = end.wrapping_add(1);
        let mut stop = start;
        while stop < length && byte(bytes, stop) != b':' {
            stop = stop.wrapping_add(1);
        }
        mode.has_external = true;
        mode.external_start = start;
        mode.external_length = stop.wrapping_sub(start);
        if stop < length {
            let internal = stop.wrapping_add(1);
            let mut finish = internal;
            while finish < length && byte(bytes, finish) != b':' {
                finish = finish.wrapping_add(1);
            }
            mode.has_internal = true;
            mode.internal_start = internal;
            mode.internal_length = finish.wrapping_sub(internal);
        }
    }
    if end < 1 || end > 3 {
        return false;
    }
    let main = byte(bytes, 0);
    let second = if end > 1 { byte(bytes, 1) } else { 0 };
    let third = if end > 2 { byte(bytes, 2) } else { 0 };
    // "rb+" means the same as "r+b".
    let (access, format) = if second == b'b' || second == b't' { (third, second) } else { (second, third) };
    match format {
        0 => {}
        b'b' => mode.read_mode = ReadMode::Binary,
        b't' => mode.read_mode = ReadMode::Text,
        _ => return false,
    }
    mode.flags = match (main, access) {
        (b'r', 0) => READ_ONLY,
        (b'r', b'+') => READ_WRITE,
        (b'w', 0) => WRITE_ONLY | open_flags::CREATE | open_flags::TRUNCATE,
        (b'w', b'+') => READ_WRITE | open_flags::CREATE | open_flags::TRUNCATE,
        (b'a', 0) => WRITE_ONLY | open_flags::CREATE | open_flags::APPEND,
        (b'a', b'+') => READ_WRITE | open_flags::CREATE | open_flags::APPEND,
        _ => return false,
    };
    true
}

#[cfg(target_os = "macos")]
pub(crate) const CLOSE_ON_EXEC: i32 = 0x0100_0000;
#[cfg(not(target_os = "macos"))]
pub(crate) const CLOSE_ON_EXEC: i32 = 0x0008_0000;

use crate::{
    send_with_arguments as send,
    value::{coerce_value, intern_method_name, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_void, CStr};

extern "C" {
    fn nat_rust_io_value_is_encoding(value: Value) -> bool;
    fn nat_rust_value_is_string(value: Value) -> bool;
    fn nat_rust_value_is_integer(value: Value) -> bool;
    fn nat_rust_env_warn_message(env: *mut c_void, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_ensure_no_extra_keywords(env: *mut c_void, kwargs: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
}

fn string_bytes(string: Value) -> (*const u8, usize) {
    let pointer = string.to_bits() as *mut c_void;
    unsafe { (nat_rust_string_bytes(pointer), nat_rust_string_length(pointer)) }
}

// The options for opening a stream, parsed from a mode argument and the
// open keywords. Keep this layout in sync with OpenOptions in ioutil.cpp.
#[repr(C)]
pub(crate) struct OpenOptions {
    pub(crate) flags: i32,
    read_mode: ReadMode,
    pub(crate) has_mode: bool,
    pub(crate) autoclose: bool,
    pub(crate) external_encoding: *mut c_void,
    pub(crate) internal_encoding: *mut c_void,
    pub(crate) path: *mut c_void,
}

type Ne = *mut c_void;

fn text(value: &CStr, ne: Ne) -> RubyResult<Value> {
    crate::format_start(value, ne)
}

fn argument_error<T>(env: *mut c_void, message: Value, ne: Ne) -> RubyResult<T> {
    let class = crate::top_level_constant(env, c"ArgumentError", ne)?;
    let exception = send(env, class, c"new", &[message], ne)?;
    unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }?;
    unsafe { abort() }
}

extern "C" {
    fn abort() -> !;
}

fn find_encoding(env: *mut c_void, name: Value, ne: Ne) -> RubyResult<*mut c_void> {
    if unsafe { nat_rust_io_value_is_encoding(name) } {
        return Ok(name.to_bits() as *mut c_void);
    }
    let name = coerce_value(env, name, ValueConversion::String, ne)?;
    let class = crate::top_level_constant(env, c"Encoding", ne)?;
    Ok(send(env, class, c"find", &[name], ne)?.to_bits() as *mut c_void)
}

// Removes a keyword from the open keywords, returning None when absent.
fn take(env: *mut c_void, kwargs: Value, name: &CStr, ne: Ne) -> RubyResult<Option<Value>> {
    if kwargs.is_nil() {
        return Ok(None);
    }
    let key = intern_method_name(name, ne)?;
    if !send(env, kwargs, c"key?", &[key], ne)?.is_truthy() {
        return Ok(None);
    }
    Ok(Some(send(env, kwargs, c"delete", &[key], ne)?))
}

fn has_key(env: *mut c_void, kwargs: Value, name: &CStr, ne: Ne) -> RubyResult<bool> {
    if kwargs.is_nil() {
        return Ok(false);
    }
    let key = intern_method_name(name, ne)?;
    Ok(send(env, kwargs, c"key?", &[key], ne)?.is_truthy())
}

fn slice(env: *mut c_void, string: Value, start: usize, length: usize, ne: Ne) -> RubyResult<Value> {
    send(env, string, c"byteslice", &[Value::from_fixnum(start as i64), Value::from_fixnum(length as i64)], ne)
}

fn parse_mode_object(env: *mut c_void, mode: Value, options: &mut OpenOptions, ne: Ne) -> RubyResult<()> {
    if mode.is_nil() {
        return Ok(());
    }
    options.has_mode = true;
    let mut mode = mode;
    if !unsafe { nat_rust_value_is_integer(mode) } && !unsafe { nat_rust_value_is_string(mode) } {
        if crate::responds_to(env, mode, c"to_str", ne)? {
            mode = coerce_value(env, mode, ValueConversion::String, ne)?;
        } else if crate::responds_to(env, mode, c"to_int", ne)? {
            mode = coerce_value(env, mode, ValueConversion::Integer, ne)?;
        }
    }
    if let Some(flags) = mode.as_fixnum() {
        options.flags = flags as i32;
        return Ok(());
    }
    if !unsafe { nat_rust_value_is_string(mode) } {
        crate::value::conversion_error(env, mode, c"String", crate::value::ConversionError::Implicit, ne)?;
    }
    let (bytes, length) = string_bytes(mode);
    let mut access = AccessMode {
        flags: 0,
        read_mode: ReadMode::None,
        external_start: 0,
        external_length: 0,
        internal_start: 0,
        internal_length: 0,
        has_external: false,
        has_internal: false,
    };
    let valid = parse(bytes, length, &mut access);
    // As with String#split, trailing empty names are absent.
    let has_internal = access.has_internal && access.internal_length > 0;
    let has_external = access.has_external && (access.external_length > 0 || has_internal);
    if has_external {
        let name = slice(env, mode, access.external_start, access.external_length, ne)?;
        options.external_encoding = find_encoding(env, name, ne)?;
    }
    if has_internal {
        let name = slice(env, mode, access.internal_start, access.internal_length, ne)?;
        options.internal_encoding = find_encoding(env, name, ne)?;
    }
    if !valid {
        let mut end: usize = 0;
        while end < length && byte(bytes, end) != b':' {
            end = end.wrapping_add(1);
        }
        let message = text(c"invalid access mode ", ne)?;
        send(env, message, c"<<", &[slice(env, mode, 0, end, ne)?], ne)?;
        return argument_error(env, message, ne);
    }
    options.read_mode = access.read_mode;
    options.flags = access.flags;
    Ok(())
}

fn ignoring_encoding(env: *mut c_void, encoding: Value, used: &CStr, ne: Ne) -> RubyResult<()> {
    let message = text(c"Ignoring encoding parameter ", ne)?;
    send(env, message, c"<<", &[send(env, encoding, c"inspect", &[], ne)?], ne)?;
    send(env, message, c"<<", &[text(used, ne)?], ne)?;
    let mut detail = 0;
    let status = unsafe { nat_rust_env_warn_message(env, message, ne, &mut detail) };
    crate::read_outcome(status, detail).map(|_| ())
}

pub(crate) fn parse_open_options(env: *mut c_void, mode: Value, kwargs: Value, options: &mut OpenOptions, ne: Ne) -> RubyResult<()> {
    parse_mode_object(env, mode, options, ne)?;
    if let Some(mode) = take(env, kwargs, c"mode", ne)?.filter(|value| !value.is_nil()) {
        if options.has_mode {
            return argument_error(env, text(c"mode specified twice", ne)?, ne);
        }
        parse_mode_object(env, mode, options, ne)?;
    }
    if let Some(flags) = take(env, kwargs, c"flags", ne)?.filter(|value| !value.is_nil()) {
        let flags = coerce_value(env, flags, ValueConversion::Integer, ne)?;
        options.flags |= flags.as_fixnum().unwrap_or(0) as i32;
    }
    options.flags |= CLOSE_ON_EXEC;

    if let Some(encoding) = take(env, kwargs, c"encoding", ne)?.filter(|value| !value.is_nil()) {
        if !options.external_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice", ne)?, ne);
        } else if has_key(env, kwargs, c"external_encoding", ne)? {
            ignoring_encoding(env, encoding, c", external_encoding is used", ne)?;
        } else if has_key(env, kwargs, c"internal_encoding", ne)? {
            ignoring_encoding(env, encoding, c", internal_encoding is used", ne)?;
        } else if unsafe { nat_rust_io_value_is_encoding(encoding) } {
            options.external_encoding = encoding.to_bits() as *mut c_void;
        } else {
            let mut name = coerce_value(env, encoding, ValueConversion::String, ne)?;
            let colon = text(c":", ne)?;
            if send(env, name, c"include?", &[colon], ne)?.is_truthy() {
                let parts = send(env, name, c"split", &[colon], ne)?;
                name = send(env, parts, c"[]", &[Value::from_fixnum(0)], ne)?;
                let internal = send(env, parts, c"[]", &[Value::from_fixnum(1)], ne)?;
                options.internal_encoding = find_encoding(env, internal, ne)?;
            }
            options.external_encoding = find_encoding(env, name, ne)?;
        }
    }
    if let Some(encoding) = take(env, kwargs, c"external_encoding", ne)?.filter(|value| !value.is_nil()) {
        if !options.external_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice", ne)?, ne);
        }
        options.external_encoding = find_encoding(env, encoding, ne)?;
    }
    if let Some(encoding) = take(env, kwargs, c"internal_encoding", ne)?.filter(|value| !value.is_nil()) {
        if !options.internal_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice", ne)?, ne);
        }
        let name = if unsafe { nat_rust_io_value_is_encoding(encoding) } {
            encoding
        } else {
            coerce_value(env, encoding, ValueConversion::String, ne)?
        };
        let dash = text(c"-", ne)?;
        if !send(env, name, c"==", &[dash], ne)?.is_truthy() {
            options.internal_encoding = find_encoding(env, name, ne)?;
            if options.external_encoding == options.internal_encoding {
                options.internal_encoding = core::ptr::null_mut();
            }
        }
    }
    if let Some(textmode) = take(env, kwargs, c"textmode", ne)?.filter(|value| !value.is_nil()) {
        match options.read_mode {
            ReadMode::Binary => return argument_error(env, text(c"both textmode and binmode specified", ne)?, ne),
            ReadMode::Text => return argument_error(env, text(c"textmode specified twice", ne)?, ne),
            ReadMode::None => {}
        }
        if textmode.is_truthy() {
            options.read_mode = ReadMode::Text;
        }
    }
    if let Some(binmode) = take(env, kwargs, c"binmode", ne)?.filter(|value| !value.is_nil()) {
        match options.read_mode {
            ReadMode::Binary => return argument_error(env, text(c"binmode specified twice", ne)?, ne),
            ReadMode::Text => return argument_error(env, text(c"both textmode and binmode specified", ne)?, ne),
            ReadMode::None => {}
        }
        if binmode.is_truthy() {
            options.read_mode = ReadMode::Binary;
        }
    }
    options.autoclose = match take(env, kwargs, c"autoclose", ne)? {
        Some(value) => value.is_truthy(),
        None => true,
    };
    if let Some(path) = take(env, kwargs, c"path", ne)? {
        options.path = crate::dir_object::path_argument(env, path, ne)?.to_bits() as *mut c_void;
    }
    if options.external_encoding.is_null() {
        match options.read_mode {
            ReadMode::Binary => options.external_encoding = unsafe { crate::string_object::nat_rust_binary_encoding() },
            ReadMode::Text => options.external_encoding = crate::string_object::utf8_encoding(),
            ReadMode::None => {}
        }
    }
    if !kwargs.is_nil() {
        let mut detail = 0;
        let status = unsafe { nat_rust_ensure_no_extra_keywords(env, kwargs, ne, &mut detail) };
        crate::read_outcome(status, detail)?;
    }
    Ok(())
}

/// # Safety
///
/// The environment, mode, and keyword Hash (or nil) are live, `options` is
/// writable, and both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_parse_open_options(
    env: *mut c_void, mode: Value, kwargs: Value, options: *mut OpenOptions, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let options = unsafe { &mut *options };
    let result = parse_open_options(env, mode, kwargs, options, native_exception).map(|_| Value::NIL);
    unsafe { crate::write_value_outcome(result, payload) }
}

const ACCESS_MODE: i32 = 3;

pub(crate) fn empty_options() -> OpenOptions {
    OpenOptions {
        flags: READ_ONLY,
        read_mode: ReadMode::None,
        has_mode: false,
        autoclose: false,
        external_encoding: core::ptr::null_mut(),
        internal_encoding: core::ptr::null_mut(),
        path: core::ptr::null_mut(),
    }
}

fn encoding_value(encoding: *mut c_void) -> Value {
    if encoding.is_null() { Value::NIL } else { Value::from_bits(encoding as u64) }
}

extern "C" {
    fn open(path: *const core::ffi::c_char, flags: i32, ...) -> i32;
    #[cfg_attr(target_os = "macos", link_name = "__error")]
    #[cfg_attr(not(target_os = "macos"), link_name = "__errno_location")]
    fn errno_location() -> *mut i32;
}

// IO.read's keywords: [external_encoding, internal_encoding, readable].
crate::rust_call::rust_call!(nat_rust_io_read_options, |env, _, args, ne| {
    let mut options = empty_options();
    parse_open_options(env, Value::NIL, args.get(0), &mut options, ne)?;
    let readable = options.flags & ACCESS_MODE != WRITE_ONLY;
    let (_, array) = crate::array_object::ArrayHandle::create(3, ne)?;
    send(env, array, c"<<", &[encoding_value(options.external_encoding)], ne)?;
    send(env, array, c"<<", &[encoding_value(options.internal_encoding)], ne)?;
    send(env, array, c"<<", &[Value::from_bool(readable)], ne)?;
    Ok(array)
});

// IO.sysopen(path, mode = nil, perm = 0666): the new descriptor.
crate::rust_call::rust_call!(nat_rust_io_sysopen, |env, _, args, ne| {
    let mut options = empty_options();
    parse_open_options(env, args.get(1), Value::NIL, &mut options, ne)?;
    let permissions = if args.get(2).is_nil() {
        0o666
    } else {
        coerce_value(env, args.get(2), ValueConversion::Integer, ne)?.as_fixnum().unwrap_or(0) as u32
    };
    let path = crate::dir_object::path_argument(env, args.get(0), ne)?;
    let (bytes, length) = string_bytes(path);
    let mut copy = crate::byte_buffer::Bytes::new();
    let mut index: usize = 0;
    while index < length {
        copy.push(byte(bytes, index));
        index = index.wrapping_add(1);
    }
    copy.push(0);
    let fd = unsafe { open(copy.data.cast(), options.flags, permissions as core::ffi::c_uint) };
    if fd < 0 {
        let code = unsafe { errno_location().read() };
        let class = crate::top_level_constant(env, c"SystemCallError", ne)?;
        let exception = send(env, class, c"exception", &[path, Value::from_fixnum(code as i64)], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    Ok(Value::from_fixnum(fd as i64))
});
