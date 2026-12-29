// IO mode string parsing.

use crate::array_object::ArrayObject;
use crate::object::Gc;
#[cfg(target_os = "macos")]
mod open_flags {
    pub(crate) const EXCLUSIVE: i32 = 0x800;
    pub(crate) const CREATE: i32 = 0x200;
    pub(crate) const TRUNCATE: i32 = 0x400;
    pub(crate) const APPEND: i32 = 0x8;
}

#[cfg(not(target_os = "macos"))]
mod open_flags {
    pub(crate) const EXCLUSIVE: i32 = 0x80;
    pub(crate) const CREATE: i32 = 0x40;
    pub(crate) const TRUNCATE: i32 = 0x200;
    pub(crate) const APPEND: i32 = 0x400;
}

pub(crate) use open_flags::{APPEND, CREATE, TRUNCATE};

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

fn byte(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().unwrap_or(0)
}

// Parses "r", "w+", "rb", "r+t:UTF-8:EUC-JP" and similar. Returns false
// for an invalid access mode.
fn parse(bytes: &[u8], length: usize, mode: &mut AccessMode) -> bool {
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
    if end < 1 || end > 4 {
        return false;
    }
    let main = byte(bytes, 0);
    let mut access = 0;
    let mut exclusive = false;
    for index in 1..end {
        match byte(bytes, index) {
            b'+' if access == 0 => access = b'+',
            b'b' if matches!(mode.read_mode, ReadMode::None) => mode.read_mode = ReadMode::Binary,
            b't' if matches!(mode.read_mode, ReadMode::None) => mode.read_mode = ReadMode::Text,
            b'x' if main == b'w' && !exclusive => exclusive = true,
            _ => return false,
        }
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
    if exclusive {
        mode.flags |= open_flags::EXCLUSIVE;
    }
    true
}

#[cfg(target_os = "macos")]
pub(crate) const CLOSE_ON_EXEC: i32 = 0x0100_0000;
#[cfg(not(target_os = "macos"))]
pub(crate) const CLOSE_ON_EXEC: i32 = 0x0008_0000;

use crate::{
    send_with_arguments as send,
    value::{coerce_value, intern_method_name, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_void, CStr};

fn string_bytes(string: Value) -> alloc::vec::Vec<u8> {
    let pointer = string.to_bits() as *mut c_void;
    crate::string_object::string_to_vec(pointer)
}

// The options for opening a stream, parsed from a mode argument and the
// open keywords. Keep this layout in sync with OpenOptions in ioutil.cpp.
#[repr(C)]
pub(crate) struct OpenOptions {
    pub(crate) flags: i32,
    read_mode: ReadMode,
    pub(crate) has_mode: bool,
    pub(crate) bom: bool,
    pub(crate) autoclose: bool,
    pub(crate) external_encoding: *mut c_void,
    pub(crate) internal_encoding: *mut c_void,
    pub(crate) path: *mut c_void,
}

fn text(value: &CStr) -> RubyResult<Value> {
    crate::format_start(value)
}

fn argument_error<T>(env: crate::env::EnvRef, message: Value) -> RubyResult<T> {
    let class = crate::top_level_constant(env, c"ArgumentError")?;
    let exception = send(env, class, c"new", &[message])?;
    crate::env::raise_exception(env, exception)?;
    crate::abort()
}

fn find_encoding(env: crate::env::EnvRef, name: Value) -> RubyResult<*mut c_void> {
    if crate::object::is_encoding(name) {
        return Ok(name.to_bits() as *mut c_void);
    }
    let name = coerce_value(env, name, ValueConversion::String)?;
    let class = crate::top_level_constant(env, c"Encoding")?;
    Ok(send(env, class, c"find", &[name])?.to_bits() as *mut c_void)
}

// Removes a keyword from the open keywords, returning None when absent.
fn take(env: crate::env::EnvRef, kwargs: Value, name: &CStr) -> RubyResult<Option<Value>> {
    if kwargs.is_nil() {
        return Ok(None);
    }
    let key = intern_method_name(name)?;
    if !send(env, kwargs, c"key?", &[key])?.is_truthy() {
        return Ok(None);
    }
    Ok(Some(send(env, kwargs, c"delete", &[key])?))
}

pub(crate) fn take_open_permissions(env: crate::env::EnvRef, kwargs: Value, positional: Value) -> RubyResult<Value> {
    match take(env, kwargs, c"perm")?.filter(|value| !value.is_nil()) {
        Some(_) if !positional.is_nil() => argument_error(env, text(c"perm specified twice")?),
        Some(permissions) => Ok(permissions),
        None => Ok(positional),
    }
}

fn has_key(env: crate::env::EnvRef, kwargs: Value, name: &CStr) -> RubyResult<bool> {
    if kwargs.is_nil() {
        return Ok(false);
    }
    let key = intern_method_name(name)?;
    Ok(send(env, kwargs, c"key?", &[key])?.is_truthy())
}

fn slice(env: crate::env::EnvRef, string: Value, start: usize, length: usize) -> RubyResult<Value> {
    send(env, string, c"byteslice", &[Value::from_fixnum(start as i64), Value::from_fixnum(length as i64)])
}

fn set_external_encoding(env: crate::env::EnvRef, name: Value, options: &mut OpenOptions, allow_bom: bool) -> RubyResult<()> {
    if crate::object::is_encoding(name) {
        options.external_encoding = name.to_bits() as *mut c_void;
        return Ok(());
    }
    let name = coerce_value(env, name, ValueConversion::String)?;
    let bytes = string_bytes(name);
    let with_bom = allow_bom && bytes.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"bom|"));
    let name = if with_bom { slice(env, name, 4, bytes.len() - 4)? } else { name };
    options.bom = with_bom;
    options.external_encoding = find_encoding(env, name)?;
    Ok(())
}

fn parse_mode_object(env: crate::env::EnvRef, mode: Value, options: &mut OpenOptions, allow_bom: bool) -> RubyResult<()> {
    if mode.is_nil() {
        return Ok(());
    }
    options.has_mode = true;
    let mut mode = mode;
    if !crate::object::is_integer(mode) && !crate::object::is_string(mode) {
        if crate::responds_to(env, mode, c"to_str")? {
            mode = coerce_value(env, mode, ValueConversion::String)?;
        } else if crate::responds_to(env, mode, c"to_int")? {
            mode = coerce_value(env, mode, ValueConversion::Integer)?;
        }
    }
    if let Some(flags) = mode.as_fixnum() {
        options.flags = flags as i32;
        return Ok(());
    }
    if !crate::object::is_string(mode) {
        crate::value::conversion_error(env, mode, c"String", crate::value::ConversionError::Implicit)?;
    }
    let bytes_copy = string_bytes(mode);
    let (bytes, length) = (&bytes_copy[..], bytes_copy.len());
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
        let name = slice(env, mode, access.external_start, access.external_length)?;
        set_external_encoding(env, name, options, allow_bom)?;
    }
    // An explicit "-" disables conversion to an internal encoding.
    if has_internal && !(access.internal_length == 1 && byte(bytes, access.internal_start) == b'-') {
        let name = slice(env, mode, access.internal_start, access.internal_length)?;
        options.internal_encoding = find_encoding(env, name)?;
    }
    if !valid {
        let mut end: usize = 0;
        while end < length && byte(bytes, end) != b':' {
            end = end.wrapping_add(1);
        }
        let message = text(c"invalid access mode ")?;
        send(env, message, c"<<", &[slice(env, mode, 0, end)?])?;
        return argument_error(env, message);
    }
    options.read_mode = access.read_mode;
    options.flags = access.flags;
    Ok(())
}

fn ignoring_encoding(env: crate::env::EnvRef, encoding: Value, used: &CStr) -> RubyResult<()> {
    let message = text(c"Ignoring encoding parameter ")?;
    send(env, message, c"<<", &[send(env, encoding, c"inspect", &[])?])?;
    send(env, message, c"<<", &[text(used)?])?;
    crate::errors::nat_rust_env_warn_message(env, message).map(|_| ())
}

pub(crate) fn parse_open_options(env: crate::env::EnvRef, mode: Value, kwargs: Value, options: &mut OpenOptions) -> RubyResult<()> {
    parse_options(env, mode, kwargs, options, false)
}

pub(crate) fn parse_file_options(env: crate::env::EnvRef, mode: Value, kwargs: Value, options: &mut OpenOptions) -> RubyResult<()> {
    parse_options(env, mode, kwargs, options, true)
}

pub(crate) fn parse_stringio_options(env: crate::env::EnvRef, mode: Value, kwargs: Value, options: &mut OpenOptions) -> RubyResult<()> {
    parse_options(env, mode, kwargs, options, true)
}

fn parse_options(env: crate::env::EnvRef, mode: Value, kwargs: Value, options: &mut OpenOptions, allow_bom: bool) -> RubyResult<()> {
    parse_mode_object(env, mode, options, allow_bom)?;
    if let Some(mode) = take(env, kwargs, c"mode")?.filter(|value| !value.is_nil()) {
        if options.has_mode {
            return argument_error(env, text(c"mode specified twice")?);
        }
        parse_mode_object(env, mode, options, allow_bom)?;
    }
    if let Some(flags) = take(env, kwargs, c"flags")?.filter(|value| !value.is_nil()) {
        let flags = coerce_value(env, flags, ValueConversion::Integer)?;
        options.flags |= flags.as_fixnum().unwrap_or(0) as i32;
    }
    options.flags |= CLOSE_ON_EXEC;

    if let Some(encoding) = take(env, kwargs, c"encoding")?.filter(|value| !value.is_nil()) {
        if !options.external_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice")?);
        } else if has_key(env, kwargs, c"external_encoding")? {
            ignoring_encoding(env, encoding, c", external_encoding is used")?;
        } else if has_key(env, kwargs, c"internal_encoding")? {
            ignoring_encoding(env, encoding, c", internal_encoding is used")?;
        } else if crate::object::is_encoding(encoding) {
            options.external_encoding = encoding.to_bits() as *mut c_void;
        } else {
            let mut name = coerce_value(env, encoding, ValueConversion::String)?;
            let colon = text(c":")?;
            if send(env, name, c"include?", &[colon])?.is_truthy() {
                let parts = send(env, name, c"split", &[colon])?;
                name = send(env, parts, c"[]", &[Value::from_fixnum(0)])?;
                let internal = send(env, parts, c"[]", &[Value::from_fixnum(1)])?;
                options.internal_encoding = find_encoding(env, internal)?;
            }
            set_external_encoding(env, name, options, allow_bom)?;
        }
    }
    if let Some(encoding) = take(env, kwargs, c"external_encoding")?.filter(|value| !value.is_nil()) {
        if !options.external_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice")?);
        }
        set_external_encoding(env, encoding, options, allow_bom)?;
    }
    if let Some(encoding) = take(env, kwargs, c"internal_encoding")?.filter(|value| !value.is_nil()) {
        if !options.internal_encoding.is_null() {
            return argument_error(env, text(c"encoding specified twice")?);
        }
        let name = if crate::object::is_encoding(encoding) { encoding } else { coerce_value(env, encoding, ValueConversion::String)? };
        let dash = text(c"-")?;
        if !send(env, name, c"==", &[dash])?.is_truthy() {
            options.internal_encoding = find_encoding(env, name)?;
            if options.external_encoding == options.internal_encoding {
                options.internal_encoding = core::ptr::null_mut();
            }
        }
    }
    if let Some(textmode) = take(env, kwargs, c"textmode")?.filter(|value| !value.is_nil()) {
        match options.read_mode {
            ReadMode::Binary => return argument_error(env, text(c"both textmode and binmode specified")?),
            ReadMode::Text => return argument_error(env, text(c"textmode specified twice")?),
            ReadMode::None => {}
        }
        if textmode.is_truthy() {
            options.read_mode = ReadMode::Text;
        }
    }
    if let Some(binmode) = take(env, kwargs, c"binmode")?.filter(|value| !value.is_nil()) {
        match options.read_mode {
            ReadMode::Binary => return argument_error(env, text(c"binmode specified twice")?),
            ReadMode::Text => return argument_error(env, text(c"both textmode and binmode specified")?),
            ReadMode::None => {}
        }
        if binmode.is_truthy() {
            options.read_mode = ReadMode::Binary;
        }
    }
    options.autoclose = match take(env, kwargs, c"autoclose")? {
        Some(value) => value.is_truthy(),
        None => true,
    };
    if let Some(path) = take(env, kwargs, c"path")? {
        options.path = crate::dir_object::path_argument(env, path)?.to_bits() as *mut c_void;
    }
    if options.external_encoding.is_null() {
        match options.read_mode {
            ReadMode::Binary => options.external_encoding = crate::encoding::nat_rust_binary_encoding(),
            ReadMode::Text => options.external_encoding = crate::string_object::utf8_encoding(),
            ReadMode::None => {}
        }
    }
    if !kwargs.is_nil() {
        crate::exception_object::nat_rust_ensure_no_extra_keywords(env, kwargs)?;
    }
    Ok(())
}

const ACCESS_MODE: i32 = 3;

pub(crate) fn empty_options() -> OpenOptions {
    OpenOptions {
        flags: READ_ONLY,
        read_mode: ReadMode::None,
        has_mode: false,
        bom: false,
        autoclose: false,
        external_encoding: core::ptr::null_mut(),
        internal_encoding: core::ptr::null_mut(),
        path: core::ptr::null_mut(),
    }
}

fn encoding_value(encoding: *mut c_void) -> Value {
    if encoding.is_null() {
        Value::NIL
    } else {
        Value::from_bits(encoding as u64)
    }
}

extern "C" {
    fn open(path: *const core::ffi::c_char, flags: i32, ...) -> i32;
}

pub(crate) fn path_c_string(env: crate::env::EnvRef, path: Value) -> RubyResult<crate::byte_buffer::Bytes> {
    crate::string_object::string_to_c_bytes(env, path, b"path name contains null byte")
}

// IO.read's keywords: [external_encoding, internal_encoding, readable, bom].
crate::rust_call::rust_call!(nat_rust_io_read_options, |env, _, args| {
    let mut options = empty_options();
    parse_file_options(env, Value::NIL, args.get(0), &mut options)?;
    let readable = options.flags & ACCESS_MODE != WRITE_ONLY;
    let (_, array) = Gc::<ArrayObject>::create(4)?;
    send(env, array, c"<<", &[encoding_value(options.external_encoding)])?;
    send(env, array, c"<<", &[encoding_value(options.internal_encoding)])?;
    send(env, array, c"<<", &[Value::from_bool(readable)])?;
    send(env, array, c"<<", &[Value::from_bool(options.bom)])?;
    Ok(array)
});

// IO.sysopen(path, mode = nil, perm = 0666): the new descriptor.
crate::rust_call::rust_call!(nat_rust_io_sysopen, |env, _, args| {
    let mut options = empty_options();
    parse_open_options(env, args.get(1), Value::NIL, &mut options)?;
    let permissions = if args.get(2).is_nil() {
        0o666
    } else {
        coerce_value(env, args.get(2), ValueConversion::Integer)?.as_fixnum().unwrap_or(0) as u32
    };
    let path = crate::dir_object::path_argument(env, args.get(0))?;
    let copy = path_c_string(env, path)?;
    let fd = unsafe { open(copy.as_ptr().cast(), options.flags, permissions as core::ffi::c_uint) };
    if fd < 0 {
        let code = crate::sys::errno();
        let class = crate::top_level_constant(env, c"SystemCallError")?;
        let exception = send(env, class, c"exception", &[path, Value::from_fixnum(code as i64)])?;
        return crate::env::raise_exception(env, exception);
    }
    Ok(Value::from_fixnum(fd as i64))
});
