// Encoding::Converter and String#encode, built on the transcoding loop in
// transcode.rs.

use super::transcode::{
    append, transcode, transcode_directly, ConvertRequest, ConvertResult, ConvertState, DirectOutcome, AFTER_OUTPUT,
    CRLF_NEWLINE, CR_NEWLINE, DECODE_ERROR, INVALID_REPLACE, LF_NEWLINE, NO_ERROR, PARTIAL_INPUT, UNDEF_REPLACE,
    UNIVERSAL_NEWLINE, XML_ATTR_CONTENT, XML_TEXT,
};
use crate::{
    array_object::ArrayHandle,
    byte_buffer::Bytes,
    env::raise_prepared,
    integer_methods::integer_error,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments,
    string_object::string_from_bytes,
    top_level_constant,
    value::{coerce_value, intern_method_name, ValueConversion},
    RubyResult, Status, Value,
};
use core::ffi::{c_void, CStr};

type Ne = *mut c_void;

const BINARY: usize = 1;
const US_ASCII: usize = 2;
const UTF_8: usize = 3;
const UTF_32LE: usize = 4;
const UTF_32BE: usize = 5;
const UTF_16LE: usize = 6;
const UTF_16BE: usize = 7;
const UTF_16: usize = 53;
const UTF_32: usize = 54;

// Shared with the native EncodingConverterObject, which marks the objects
// for the collector. Null strings are empty.
#[repr(C)]
pub(crate) struct ConverterState {
    source: *mut c_void,
    destination: *mut c_void,
    replacement: *mut c_void,
    input_buffer: *mut c_void,
    output_buffer: *mut c_void,
    error_bytes: *mut c_void,
    readagain: *mut c_void,
    last_readagain: *mut c_void,
    error_source: *mut c_void,
    error_destination: *mut c_void,
    error_codepoint: i64,
    flags: i32,
    last_result: i32,
    finished: bool,
    needs_bom: bool,
}

extern "C" {
    fn nat_rust_encoding_object(number: usize) -> *mut c_void;
    fn nat_rust_converter_default_internal() -> *mut c_void;
    fn nat_rust_replace_string_contents(
        env: *mut c_void, receiver: *mut c_void, result: *mut c_void, ne: Ne, payload: *mut u64,
    ) -> Status;
    fn nat_rust_ensure_no_extra_keywords(env: *mut c_void, kwargs: Value, ne: Ne, payload: *mut u64) -> Status;
    fn abort() -> !;
}

fn pointer(value: Value) -> *mut c_void {
    value.to_bits() as *mut c_void
}

fn value(pointer: *mut c_void) -> Value {
    if pointer.is_null() { Value::NIL } else { Value::from_bits(pointer as u64) }
}

fn state_of(converter: Value) -> &'static mut ConverterState {
    unsafe { &mut *converter_state(converter) }
}

fn encoding_object(number: usize) -> *mut c_void {
    unsafe { nat_rust_encoding_object(number) }
}

fn number_of(encoding: *mut c_void) -> usize {
    unsafe { crate::string_object::encoding_number(encoding) }
}

fn is_ascii_compatible(encoding: *mut c_void) -> bool {
    super::nat_rust_encoding_property(number_of(encoding), super::EncodingProperty::AsciiCompatible) != 0
}

// Bare UTF-16 and UTF-32 write big-endian output after their BOM.
fn output_encoding(destination: usize) -> usize {
    match destination {
        UTF_16 => UTF_16BE,
        UTF_32 => UTF_32BE,
        other => other,
    }
}

fn copy_bytes(output: &mut Bytes, bytes: *const u8, length: usize) {
    append(output, bytes, length);
}

fn read_string(string: *mut c_void, output: &mut Bytes) {
    if !string.is_null() {
        copy_bytes(output, unsafe { crate::string_object::string_bytes_address(string) }, unsafe { crate::string_object::string_length_at(string) });
    }
}

fn string_length(string: *mut c_void) -> usize {
    if string.is_null() { 0 } else { unsafe { crate::string_object::string_length_at(string) } }
}

fn new_string(bytes: *const u8, length: usize, encoding: *mut c_void, ne: Ne) -> RubyResult<Value> {
    string_from_bytes(bytes, length, encoding, ne)
}

fn store(bytes: *const u8, length: usize, ne: Ne) -> RubyResult<*mut c_void> {
    if length == 0 {
        return Ok(core::ptr::null_mut());
    }
    Ok(pointer(new_string(bytes, length, encoding_object(BINARY), ne)?))
}

fn replace_contents(env: *mut c_void, string: Value, result: Value, ne: Ne) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_replace_string_contents(env, pointer(string), pointer(result), ne, &mut detail) };
    crate::read_outcome(status, detail).map(|_| ())
}

// An encoding the way Encoding.find looks one up, or only by name; null when
// there is none.
fn find_encoding(env: *mut c_void, encoding: Value, by_name: bool, ne: Ne) -> RubyResult<*mut c_void> {
    if unsafe { crate::object::is_encoding(encoding) } {
        return Ok(encoding.to_bits() as *mut c_void);
    }
    if by_name {
        let name = crate::value::coerce_value(env, encoding, crate::value::ValueConversion::String, ne)?;
        let name = name.to_bits() as *mut c_void;
        return Ok(crate::encoding::encoding_named(unsafe { crate::string_object::string_bytes_address(name) }, unsafe { crate::string_object::string_length_at(name) }));
    }
    let found = crate::encoding::find_encoding(env, encoding, ne)?;
    Ok(if unsafe { crate::object::is_encoding(found) } { found.to_bits() as *mut c_void } else { core::ptr::null_mut() })
}

fn symbol(name: &CStr, ne: Ne) -> RubyResult<Value> {
    intern_method_name(name, ne)
}

fn is_symbol(value: Value, name: &CStr, ne: Ne) -> RubyResult<bool> {
    Ok(value.to_bits() == symbol(name, ne)?.to_bits())
}

fn option(env: *mut c_void, hash: Value, name: &CStr, remove: bool, ne: Ne) -> RubyResult<Value> {
    let method = if remove { c"delete" } else { c"[]" };
    send_with_arguments(env, hash, method, &[symbol(name, ne)?], ne)
}

fn integer(env: *mut c_void, value: Value, ne: Ne) -> RubyResult<i64> {
    let value = coerce_value(env, value, ValueConversion::Integer, ne)?;
    Ok(value.as_fixnum().unwrap_or(i64::MAX))
}

fn text(message: &CStr, ne: Ne) -> RubyResult<Value> {
    crate::format_start(message, ne)
}

fn push(env: *mut c_void, message: Value, part: Value, ne: Ne) -> RubyResult<()> {
    send_with_arguments(env, message, c"<<", &[part], ne).map(|_| ())
}

fn push_text(env: *mut c_void, message: Value, part: &CStr, ne: Ne) -> RubyResult<()> {
    push(env, message, text(part, ne)?, ne)
}

fn name_of(env: *mut c_void, encoding: *mut c_void, ne: Ne) -> RubyResult<Value> {
    if encoding.is_null() {
        return text(c"", ne);
    }
    send_with_arguments(env, value(encoding), c"to_s", &[], ne)
}

fn ascii_name(env: *mut c_void, encoding: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let name = pointer(name_of(env, encoding, ne)?);
    let mut bytes = Bytes::new();
    read_string(name, &mut bytes);
    new_string(bytes.data, bytes.length, encoding_object(US_ASCII), ne)
}

fn hex(env: *mut c_void, codepoint: i64, ne: Ne) -> RubyResult<Value> {
    let digits = send_with_arguments(env, Value::from_fixnum(codepoint), c"to_s", &[Value::from_fixnum(16)], ne)?;
    send_with_arguments(env, digits, c"upcase", &[], ne)
}

fn encoding_class(env: *mut c_void, name: &CStr, ne: Ne) -> RubyResult<Value> {
    let encoding = top_level_constant(env, c"Encoding", ne)?;
    send_with_arguments(env, encoding, c"const_get", &[symbol(name, ne)?], ne)
}

fn new_exception(env: *mut c_void, class: &CStr, message: Value, ne: Ne) -> RubyResult<Value> {
    let class = encoding_class(env, class, ne)?;
    send_with_arguments(env, class, c"new", &[message], ne)
}

fn raise<T>(env: *mut c_void, class: &CStr, message: Value, ne: Ne) -> RubyResult<T> {
    let exception = new_exception(env, class, message, ne)?;
    unsafe { raise_prepared(env, exception.to_bits(), ne) }?;
    unsafe { abort() }
}

// "invalid byte sequence in X" or "incomplete byte sequence on X".
fn byte_sequence_message(env: *mut c_void, prefix: &CStr, encoding: *mut c_void, ne: Ne) -> RubyResult<Value> {
    let message = text(prefix, ne)?;
    push(env, message, name_of(env, encoding, ne)?, ne)?;
    Ok(message)
}

// "U+XXXX from X to Y".
fn undefined_message(
    env: *mut c_void, codepoint: i64, source: *mut c_void, destination: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let message = text(c"U+", ne)?;
    push(env, message, hex(env, codepoint, ne)?, ne)?;
    push_text(env, message, c" from ", ne)?;
    push(env, message, name_of(env, source, ne)?, ne)?;
    push_text(env, message, c" to ", ne)?;
    push(env, message, name_of(env, destination, ne)?, ne)?;
    Ok(message)
}

fn converter_not_found<T>(env: *mut c_void, source: Value, destination: Value, ne: Ne) -> RubyResult<T> {
    let message = text(c"code converter not found (", ne)?;
    push(env, message, send_with_arguments(env, source, c"to_s", &[], ne)?, ne)?;
    push_text(env, message, c" to ", ne)?;
    push(env, message, send_with_arguments(env, destination, c"to_s", &[], ne)?, ne)?;
    push_text(env, message, c")", ne)?;
    raise(env, c"ConverterNotFoundError", message, ne)
}

fn unimplemented<T>(env: *mut c_void, marker: i64, ne: Ne) -> RubyResult<T> {
    let message = if marker == super::single_byte::EBCDIC {
        c"Conversion of EBCDIC not implemented"
    } else {
        c"Conversion above Unicode Basic Latin (0x00..0x7F) not implemented"
    };
    integer_error(env, c"NotImplementedError", message, ne)
}

fn default_replacement(destination: usize, ne: Ne) -> RubyResult<*mut c_void> {
    let replacement = match destination {
        UTF_8 | UTF_16LE | UTF_16BE | UTF_16 | UTF_32LE | UTF_32BE | UTF_32 => {
            new_string(b"\xEF\xBF\xBD".as_ptr(), 3, encoding_object(UTF_8), ne)?
        }
        _ => new_string(b"?".as_ptr(), 1, encoding_object(US_ASCII), ne)?,
    };
    Ok(pointer(replacement))
}

// Converts a whole string to the converter's output encoding, without
// decorators or replacement.
fn transcode_string(env: *mut c_void, converter: Value, string: *mut c_void, ne: Ne) -> RubyResult<Result<Bytes, DirectOutcome>> {
    let source = number_of(unsafe { crate::string_object::string_encoding(string) });
    let destination = output_encoding(number_of(state_of(converter).destination));
    let mut input = Bytes::new();
    read_string(string, &mut input);
    if source == destination {
        return Ok(Ok(input));
    }
    let mut output = Bytes::new();
    let mut marker = 0;
    match unsafe { transcode_directly(source, destination, input.data, input.length, &mut output, &mut marker) } {
        DirectOutcome::Converted => Ok(Ok(output)),
        DirectOutcome::Unimplemented => unimplemented(env, marker, ne),
        outcome => Ok(Err(outcome)),
    }
}

fn transcode_to_destination(env: *mut c_void, converter: Value, string: *mut c_void, ne: Ne) -> RubyResult<Bytes> {
    match transcode_string(env, converter, string, ne)? {
        Ok(output) => Ok(output),
        Err(DirectOutcome::InvalidByteSequence) => raise(env, c"UndefinedConversionError", text(c"invalid byte sequence", ne)?, ne),
        Err(_) => raise(env, c"UndefinedConversionError", text(c"undefined conversion", ne)?, ne),
    }
}

fn convert(
    env: *mut c_void, converter: Value, input: &Bytes, position: &mut usize, output: &mut Bytes, convert_flags: i32,
    max_output: isize, ne: Ne,
) -> RubyResult<ConvertResult> {
    let state = state_of(converter);
    state.error_bytes = core::ptr::null_mut();
    state.readagain = core::ptr::null_mut();
    state.last_readagain = core::ptr::null_mut();
    state.error_codepoint = -1;
    state.error_source = core::ptr::null_mut();
    state.error_destination = core::ptr::null_mut();
    read_string(state.output_buffer, output);
    state.output_buffer = core::ptr::null_mut();
    if state.needs_bom {
        if number_of(state.destination) == UTF_16 {
            output.extend(&[0xFE, 0xFF]);
        } else {
            output.extend(&[0, 0, 0xFE, 0xFF]);
        }
        state.needs_bom = false;
    }
    let replacement =
        if state.replacement.is_null() { Bytes::new() } else { transcode_to_destination(env, converter, state.replacement, ne)? };
    let state = state_of(converter);
    let request = ConvertRequest {
        source: number_of(state.source),
        destination: output_encoding(number_of(state.destination)),
        flags: state.flags,
        convert_flags,
        input: input.data,
        input_length: input.length,
        output,
        max_output,
        replacement: replacement.data,
        replacement_length: replacement.length,
    };
    let mut outcome = ConvertState {
        error_phase: NO_ERROR,
        error_start: 0,
        error_length: 0,
        error_codepoint: -1,
        readagain_start: 0,
        readagain_length: 0,
        pending: [0; 4],
        pending_length: 0,
        marker: 0,
    };
    let result = unsafe { transcode(&request, position, &mut outcome) };
    if result == ConvertResult::Unimplemented {
        return unimplemented(env, outcome.marker, ne);
    }
    if outcome.error_phase != NO_ERROR {
        let bytes = store(input.data.wrapping_add(outcome.error_start), outcome.error_length, ne)?;
        let state = state_of(converter);
        state.error_bytes = bytes;
        let utf8 = encoding_object(UTF_8);
        let source_is_utf8 = number_of(state.source) == UTF_8;
        if outcome.error_phase == DECODE_ERROR {
            state.error_source = state.source;
            state.error_destination = if source_is_utf8 { state.destination } else { utf8 };
        } else {
            state.error_source = if source_is_utf8 { state.source } else { utf8 };
            state.error_destination = state.destination;
        }
    }
    state_of(converter).error_codepoint = outcome.error_codepoint;
    if outcome.readagain_length > 0 {
        let bytes = store(input.data.wrapping_add(outcome.readagain_start), outcome.readagain_length, ne)?;
        let state = state_of(converter);
        state.readagain = bytes;
        state.last_readagain = bytes;
    }
    if outcome.pending_length > 0 {
        let mut buffer = Bytes::new();
        read_string(state_of(converter).output_buffer, &mut buffer);
        copy_bytes(&mut buffer, outcome.pending.as_ptr(), outcome.pending_length.min(4));
        state_of(converter).output_buffer = store(buffer.data, buffer.length, ne)?;
    }
    state_of(converter).last_result = result as i32;
    Ok(result)
}

fn result_symbol(result: i32, ne: Ne) -> RubyResult<Value> {
    let name = match result {
        0 => c"invalid_byte_sequence",
        1 => c"undefined_conversion",
        2 => c"destination_buffer_full",
        3 => c"source_buffer_empty",
        4 => c"finished",
        5 => c"after_output",
        _ => c"incomplete_input",
    };
    symbol(name, ne)
}

fn truthy_option(env: *mut c_void, hash: Value, name: &CStr, remove: bool, ne: Ne) -> RubyResult<bool> {
    Ok(option(env, hash, name, remove, ne)?.is_truthy())
}

fn newline_flags(env: *mut c_void, hash: Value, remove: bool, ne: Ne) -> RubyResult<i32> {
    let mut flags = 0;
    if truthy_option(env, hash, c"universal_newline", remove, ne)? {
        flags |= UNIVERSAL_NEWLINE;
    }
    if truthy_option(env, hash, c"crlf_newline", remove, ne)? {
        flags |= CRLF_NEWLINE;
    }
    if truthy_option(env, hash, c"cr_newline", remove, ne)? {
        flags |= CR_NEWLINE;
    }
    if truthy_option(env, hash, c"lf_newline", remove, ne)? {
        flags |= LF_NEWLINE;
    }
    Ok(flags)
}

fn replace_flags(env: *mut c_void, hash: Value, remove: bool, ne: Ne) -> RubyResult<i32> {
    let mut flags = 0;
    if is_symbol(option(env, hash, c"invalid", remove, ne)?, c"replace", ne)? {
        flags |= INVALID_REPLACE;
    }
    if is_symbol(option(env, hash, c"undef", remove, ne)?, c"replace", ne)? {
        flags |= UNDEF_REPLACE;
    }
    Ok(flags)
}

// Encoding::Converter.new's option hash.
fn converter_options(env: *mut c_void, hash: Value, flags: &mut i32, replacement: &mut *mut c_void, ne: Ne) -> RubyResult<()> {
    *flags |= replace_flags(env, hash, false, ne)?;
    let replace = option(env, hash, c"replace", false, ne)?;
    if !replace.is_nil() {
        *replacement = pointer(coerce_value(env, replace, ValueConversion::String, ne)?);
    }
    let newline = option(env, hash, c"newline", false, ne)?;
    if is_symbol(newline, c"universal", ne)? {
        *flags |= UNIVERSAL_NEWLINE;
    } else if is_symbol(newline, c"crlf", ne)? {
        *flags |= CRLF_NEWLINE;
    } else if is_symbol(newline, c"cr", ne)? {
        *flags |= CR_NEWLINE;
    } else if is_symbol(newline, c"lf", ne)? {
        *flags |= LF_NEWLINE;
    }
    let xml = option(env, hash, c"xml", false, ne)?;
    if is_symbol(xml, c"text", ne)? {
        *flags |= XML_TEXT;
    } else if is_symbol(xml, c"attr", ne)? {
        *flags |= XML_ATTR_CONTENT;
    }
    *flags |= newline_flags(env, hash, false, ne)?;
    Ok(())
}

fn configure(converter: Value, source: *mut c_void, destination: *mut c_void, flags: i32, replacement: *mut c_void, ne: Ne) -> RubyResult<()> {
    let replacement = if replacement.is_null() { default_replacement(number_of(destination), ne)? } else { replacement };
    let state = state_of(converter);
    state.source = source;
    state.destination = destination;
    state.flags = flags;
    state.replacement = replacement;
    state.needs_bom = matches!(number_of(destination), UTF_16 | UTF_32);
    Ok(())
}

unsafe fn converter_initialize(
    env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let source = find_encoding(env, args.get(0), false, ne)?;
    let destination = find_encoding(env, args.get(1), false, ne)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, args.get(0), args.get(1), ne);
    }
    let mut flags = 0;
    let mut replacement = core::ptr::null_mut();
    if args.len() > 2 {
        let option = args.get(2);
        if unsafe { crate::object::is_integer(option) } {
            flags = integer(env, option, ne)? as i32;
        } else {
            let hash = coerce_value(env, option, ValueConversion::Hash, ne)?;
            converter_options(env, hash, &mut flags, &mut replacement, ne)?;
        }
    }
    if let Some(kwargs) = keywords.get(0) {
        if !kwargs.is_nil() {
            converter_options(env, kwargs, &mut flags, &mut replacement, ne)?;
        }
    }
    if source == destination && flags == 0 {
        return converter_not_found(env, value(source), value(destination), ne);
    }
    configure(receiver, source, destination, flags, replacement, ne)?;
    Ok(Value::NIL)
}

fn converter_convert(env: *mut c_void, receiver: Value, source: Value, ne: Ne) -> RubyResult<Value> {
    if state_of(receiver).finished {
        return integer_error(env, c"ArgumentError", c"converter already finished", ne);
    }
    let source = coerce_value(env, source, ValueConversion::String, ne)?;
    let mut input = Bytes::new();
    let state = state_of(receiver);
    read_string(state.input_buffer, &mut input);
    state.input_buffer = core::ptr::null_mut();
    read_string(pointer(source), &mut input);
    let mut output = Bytes::new();
    let mut position = 0;
    let result = convert(env, receiver, &input, &mut position, &mut output, PARTIAL_INPUT, -1, ne)?;
    let state = state_of(receiver);
    // Keep an incomplete trailing character for the next call.
    if result == ConvertResult::SourceBufferEmpty && !state.error_bytes.is_null() {
        state.input_buffer = state.error_bytes;
    }
    match result {
        ConvertResult::UndefinedConversion => {
            let message = undefined_message(env, state.error_codepoint, state.source, state.destination, ne)?;
            raise(env, c"UndefinedConversionError", message, ne)
        }
        ConvertResult::InvalidByteSequence => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", state.source, ne)?;
            raise(env, c"InvalidByteSequenceError", message, ne)
        }
        _ => new_string(output.data, output.length, state_of(receiver).destination, ne),
    }
}

fn converter_finish(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    state.finished = true;
    if !state.input_buffer.is_null() {
        let mut input = Bytes::new();
        read_string(state.input_buffer, &mut input);
        let mut output = Bytes::new();
        let mut position = 0;
        let result = convert(env, receiver, &input, &mut position, &mut output, 0, -1, ne)?;
        let state = state_of(receiver);
        state.input_buffer = core::ptr::null_mut();
        if result == ConvertResult::IncompleteInput {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", state.source, ne)?;
            return raise(env, c"InvalidByteSequenceError", message, ne);
        }
        if output.length > 0 {
            return new_string(output.data, output.length, state.destination, ne);
        }
    }
    new_string(core::ptr::null(), 0, state_of(receiver).destination, ne)
}

fn converter_inspect(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    let message = text(c"#<Encoding::Converter: ", ne)?;
    push(env, message, name_of(env, state.source, ne)?, ne)?;
    push_text(env, message, c" to ", ne)?;
    push(env, message, name_of(env, state.destination, ne)?, ne)?;
    push_text(env, message, c">", ne)?;
    Ok(message)
}

unsafe fn converter_primitive_convert(
    env: *mut c_void, receiver: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let destination = coerce_value(env, args.get(1), ValueConversion::String, ne)?;
    crate::assert_not_frozen(env, destination, ne)?;
    let offset = if args.len() > 2 && !args.get(2).is_nil() { integer(env, args.get(2), ne)? } else { -1 };
    let max_output = if args.len() > 3 && !args.get(3).is_nil() { integer(env, args.get(3), ne)? as isize } else { -1 };
    let mut convert_flags = 0;
    if let Some(kwargs) = keywords.get(0) {
        if !kwargs.is_nil() {
            if truthy_option(env, kwargs, c"partial_input", false, ne)? {
                convert_flags |= PARTIAL_INPUT;
            }
            if truthy_option(env, kwargs, c"after_output", false, ne)? {
                convert_flags |= AFTER_OUTPUT;
            }
        }
    }
    if offset >= 0 {
        if offset as usize > string_length(pointer(destination)) {
            return integer_error(env, c"ArgumentError", c"destination byteoffset is too big", ne);
        }
        unsafe { crate::string_object::nat_rust_truncate_string(pointer(destination), offset as usize) };
    }
    // Bytes to read again from the last call go before the new source.
    let mut input = Bytes::new();
    let state = state_of(receiver);
    let readagain_length = string_length(state.readagain);
    read_string(state.readagain, &mut input);
    state.readagain = core::ptr::null_mut();
    let source = if args.get(0).is_nil() { None } else { Some(coerce_value(env, args.get(0), ValueConversion::String, ne)?) };
    if let Some(source) = source {
        read_string(pointer(source), &mut input);
    }
    let mut output = Bytes::new();
    let mut position = 0;
    let result = convert(env, receiver, &input, &mut position, &mut output, convert_flags, max_output, ne)?;
    if let Some(source) = source {
        let consumed = position.saturating_sub(readagain_length);
        if consumed > 0 {
            let length = string_length(pointer(source));
            let mut rest = Bytes::new();
            if consumed < length {
                copy_bytes(&mut rest, unsafe { crate::string_object::string_bytes_address(pointer(source)) }.wrapping_add(consumed), length.wrapping_sub(consumed));
            }
            let remaining = new_string(rest.data, rest.length, unsafe { crate::string_object::string_encoding(pointer(source)) }, ne)?;
            replace_contents(env, source, remaining, ne)?;
        }
    }
    let mut content = Bytes::new();
    read_string(pointer(destination), &mut content);
    let limit = if max_output >= 0 && output.length > max_output as usize { max_output as usize } else { output.length };
    copy_bytes(&mut content, output.data, limit);
    if limit < output.length {
        state_of(receiver).output_buffer = store(output.data.wrapping_add(limit), output.length.wrapping_sub(limit), ne)?;
    }
    let updated = new_string(content.data, content.length, state_of(receiver).destination, ne)?;
    replace_contents(env, destination, updated, ne)?;
    result_symbol(result as i32, ne)
}

fn array(env: *mut c_void, values: &[Value], ne: Ne) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(values.len(), ne)?;
    let mut index = 0;
    while let Some(&item) = values.get(index) {
        push(env, array, item, ne)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

fn converter_primitive_errinfo(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    let result = result_symbol(state.last_result, ne)?;
    if !matches!(state.last_result, 0 | 1 | 6) {
        return array(env, &[result, Value::NIL, Value::NIL, Value::NIL, Value::NIL], ne);
    }
    let source = ascii_name(env, state.error_source, ne)?;
    let destination = ascii_name(env, state.error_destination, ne)?;
    let binary = |string: *mut c_void| {
        let mut bytes = Bytes::new();
        read_string(string, &mut bytes);
        new_string(bytes.data, bytes.length, encoding_object(BINARY), ne)
    };
    let error_bytes = binary(state_of(receiver).error_bytes)?;
    let readagain = binary(state_of(receiver).last_readagain)?;
    array(env, &[result, source, destination, error_bytes, readagain], ne)
}

fn conversion_path(env: *mut c_void, source: *mut c_void, destination: *mut c_void, flags: i32, ne: Ne) -> RubyResult<Value> {
    let (_, path) = ArrayHandle::create(2, ne)?;
    if number_of(source) == UTF_8 || number_of(destination) == UTF_8 || source == destination {
        push(env, path, array(env, &[value(source), value(destination)], ne)?, ne)?;
    } else {
        let utf8 = value(encoding_object(UTF_8));
        push(env, path, array(env, &[value(source), utf8], ne)?, ne)?;
        push(env, path, array(env, &[utf8, value(destination)], ne)?, ne)?;
    }
    let decorators = [
        (UNIVERSAL_NEWLINE, c"universal_newline"),
        (CRLF_NEWLINE, c"crlf_newline"),
        (CR_NEWLINE, c"cr_newline"),
        (LF_NEWLINE, c"lf_newline"),
        (XML_TEXT, c"xml_text_escape"),
        (XML_ATTR_CONTENT, c"xml_attr_content_escape"),
    ];
    let mut index = 0;
    while let Some(&(flag, name)) = decorators.get(index) {
        if flags & flag != 0 {
            let decorator = text(name, ne)?;
            send_with_arguments(env, decorator, c"force_encoding", &[value(encoding_object(US_ASCII))], ne)?;
            push(env, path, decorator, ne)?;
        }
        index = index.wrapping_add(1);
    }
    Ok(path)
}

fn converter_putback(env: *mut c_void, receiver: Value, args: MethodArgs, ne: Ne) -> RubyResult<Value> {
    let total = string_length(state_of(receiver).readagain);
    let mut count = total;
    if args.len() > 0 && !args.get(0).is_nil() {
        let limit = integer(env, args.get(0), ne)?;
        if limit >= 0 && (limit as usize) < count {
            count = limit as usize;
        }
    }
    let mut bytes = Bytes::new();
    read_string(state_of(receiver).readagain, &mut bytes);
    let result = new_string(bytes.data, count, state_of(receiver).source, ne)?;
    if count > 0 {
        let rest = store(bytes.data.wrapping_add(count), total.wrapping_sub(count), ne)?;
        state_of(receiver).readagain = rest;
    }
    Ok(result)
}

fn converter_last_error(env: *mut c_void, receiver: Value, ne: Ne) -> RubyResult<Value> {
    let state = state_of(receiver);
    match state.last_result {
        0 => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", state.error_source, ne)?;
            new_exception(env, c"InvalidByteSequenceError", message, ne)
        }
        6 => {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", state.error_source, ne)?;
            new_exception(env, c"InvalidByteSequenceError", message, ne)
        }
        1 => {
            let message = undefined_message(env, state.error_codepoint, state.error_source, state.error_destination, ne)?;
            new_exception(env, c"UndefinedConversionError", message, ne)
        }
        _ => Ok(Value::NIL),
    }
}

fn insert_output(env: *mut c_void, converter: Value, string: Value, ne: Ne) -> RubyResult<Result<(), DirectOutcome>> {
    let string = coerce_value(env, string, ValueConversion::String, ne)?;
    let bytes = match transcode_string(env, converter, pointer(string), ne)? {
        Ok(bytes) => bytes,
        Err(outcome) => return Ok(Err(outcome)),
    };
    let mut buffer = Bytes::new();
    read_string(state_of(converter).output_buffer, &mut buffer);
    copy_bytes(&mut buffer, bytes.data, bytes.length);
    state_of(converter).output_buffer = store(buffer.data, buffer.length, ne)?;
    Ok(Ok(()))
}

fn converter_insert_output(env: *mut c_void, receiver: Value, string: Value, ne: Ne) -> RubyResult<Value> {
    match insert_output(env, receiver, string, ne)? {
        Ok(()) => Ok(Value::NIL),
        Err(DirectOutcome::InvalidByteSequence) => raise(env, c"UndefinedConversionError", text(c"invalid byte sequence", ne)?, ne),
        Err(_) => raise(env, c"UndefinedConversionError", text(c"undefined conversion", ne)?, ne),
    }
}

fn asciicompat_encoding(env: *mut c_void, encoding: Value, ne: Ne) -> RubyResult<Value> {
    let encoding = find_encoding(env, encoding, true, ne)?;
    if encoding.is_null() || is_ascii_compatible(encoding) {
        return Ok(Value::NIL);
    }
    Ok(value(encoding_object(UTF_8)))
}

unsafe fn search_convpath(
    env: *mut c_void, _: Value, args: MethodArgs, keywords: Keywords, _: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let source = find_encoding(env, args.get(0), false, ne)?;
    let destination = find_encoding(env, args.get(1), false, ne)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, args.get(0), args.get(1), ne);
    }
    let flags = match keywords.get(0) {
        Some(kwargs) if !kwargs.is_nil() => newline_flags(env, kwargs, false, ne)?,
        _ => 0,
    };
    conversion_path(env, source, destination, flags, ne)
}

struct EncodeOptions {
    flags: i32,
    xml_attr_quote: bool,
    replacement: *mut c_void,
    fallback: Value,
}

fn encode_options(env: *mut c_void, kwargs: Value, destination: Value, ne: Ne) -> RubyResult<EncodeOptions> {
    let mut options = EncodeOptions { flags: 0, xml_attr_quote: false, replacement: core::ptr::null_mut(), fallback: Value::NIL };
    if kwargs.is_nil() {
        return Ok(options);
    }
    let kwargs = send_with_arguments(env, kwargs, c"dup", &[], ne)?;
    options.flags |= replace_flags(env, kwargs, true, ne)?;
    let replace = option(env, kwargs, c"replace", true, ne)?;
    if !replace.is_nil() {
        let replace = coerce_value(env, replace, ValueConversion::String, ne)?;
        let copy = unsafe { crate::object::duplicate_value(env, replace, ne) }?;
        options.replacement = pointer(encode_in_place(env, copy, Some(destination), None, Value::NIL, ne)?);
    }
    let xml = option(env, kwargs, c"xml", true, ne)?;
    if !xml.is_nil() {
        if is_symbol(xml, c"attr", ne)? {
            options.flags |= XML_ATTR_CONTENT;
            options.xml_attr_quote = true;
        } else if is_symbol(xml, c"text", ne)? {
            options.flags |= XML_TEXT;
        } else {
            let message = crate::format_start(c"unexpected value for xml option: ", ne)?;
            push(env, message, send_with_arguments(env, xml, c"inspect", &[], ne)?, ne)?;
            let class = top_level_constant(env, c"ArgumentError", ne)?;
            let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
            unsafe { raise_prepared(env, exception.to_bits(), ne) }?;
        }
    }
    options.flags |= newline_flags(env, kwargs, true, ne)?;
    let fallback = option(env, kwargs, c"fallback", true, ne)?;
    if !fallback.is_nil() {
        options.fallback = fallback;
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_ensure_no_extra_keywords(env, kwargs, ne, &mut detail) };
    crate::read_outcome(status, detail)?;
    Ok(options)
}

fn fallback_value(env: *mut c_void, fallback: Value, character: Value, ne: Ne) -> RubyResult<Value> {
    if crate::responds_to(env, fallback, c"[]", ne)? {
        return send_with_arguments(env, fallback, c"[]", &[character], ne);
    }
    if crate::responds_to(env, fallback, c"call", ne)? {
        return send_with_arguments(env, fallback, c"call", &[character], ne);
    }
    Ok(Value::NIL)
}

// String#encode!(destination = Encoding.default_internal || UTF-8, source = encoding, **options).
fn encode_in_place(
    env: *mut c_void, string: Value, destination: Option<Value>, source: Option<Value>, kwargs: Value, ne: Ne,
) -> RubyResult<Value> {
    crate::assert_not_frozen(env, string, ne)?;
    let destination_value = destination.unwrap_or_else(|| {
        let internal = unsafe { nat_rust_converter_default_internal() };
        value(if internal.is_null() { encoding_object(UTF_8) } else { internal })
    });
    let source_value = source.unwrap_or_else(|| value(unsafe { crate::string_object::string_encoding(pointer(string)) }));
    let options = encode_options(env, kwargs, destination_value, ne)?;
    let source = find_encoding(env, source_value, true, ne)?;
    let destination = find_encoding(env, destination_value, true, ne)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, source_value, destination_value, ne);
    }
    if source == destination && options.flags == 0 {
        unsafe { crate::string_object::nat_rust_set_string_encoding(pointer(string), destination) };
        return Ok(string);
    }
    if number_of(source) == BINARY && number_of(destination) == BINARY {
        return Ok(string);
    }
    let class = encoding_class(env, c"Converter", ne)?;
    let converter = send_with_arguments(env, class, c"allocate", &[], ne)?;
    configure(converter, source, destination, options.flags, options.replacement, ne)?;

    let mut output = Bytes::new();
    if options.xml_attr_quote {
        output.push(b'"');
    }
    let mut input = Bytes::new();
    read_string(pointer(string), &mut input);
    let mut position = 0;
    let mut result = convert(env, converter, &input, &mut position, &mut output, 0, -1, ne)?;
    while result == ConvertResult::UndefinedConversion && !options.fallback.is_nil() {
        let mut bytes = [0u8; 4];
        let size = unsafe { super::encode(number_of(source), state_of(converter).error_codepoint, bytes.as_mut_ptr()) };
        let character = new_string(bytes.as_ptr(), size.min(4), source, ne)?;
        let replacement = fallback_value(env, options.fallback, character, ne)?;
        if replacement.is_nil() {
            break;
        }
        if insert_output(env, converter, replacement, ne)?.is_err() {
            return integer_error(env, c"ArgumentError", c"too big fallback string", ne);
        }
        result = convert(env, converter, &input, &mut position, &mut output, 0, -1, ne)?;
    }
    match result {
        ConvertResult::InvalidByteSequence => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", source, ne)?;
            return raise(env, c"InvalidByteSequenceError", message, ne);
        }
        ConvertResult::UndefinedConversion => {
            let codepoint = state_of(converter).error_codepoint;
            let message = if number_of(source) == UTF_8 {
                undefined_message(env, codepoint, source, destination, ne)?
            } else {
                // "U+XXXX to Y in conversion from X to UTF-8 to Y".
                let message = text(c"U+", ne)?;
                push(env, message, hex(env, codepoint, ne)?, ne)?;
                push_text(env, message, c" to ", ne)?;
                push(env, message, name_of(env, destination, ne)?, ne)?;
                push_text(env, message, c" in conversion from ", ne)?;
                push(env, message, name_of(env, source, ne)?, ne)?;
                push_text(env, message, c" to UTF-8 to ", ne)?;
                push(env, message, name_of(env, destination, ne)?, ne)?;
                message
            };
            return raise(env, c"UndefinedConversionError", message, ne);
        }
        ConvertResult::IncompleteInput => {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", source, ne)?;
            return raise(env, c"InvalidByteSequenceError", message, ne);
        }
        _ => {}
    }
    if options.xml_attr_quote {
        output.push(b'"');
    }
    let encoded = new_string(output.data, output.length, destination, ne)?;
    replace_contents(env, string, encoded, ne)?;
    Ok(string)
}

fn optional(args: &MethodArgs, index: usize) -> Option<Value> {
    if index < args.len() { Some(args.get(index)) } else { None }
}

fn keyword_hash(keywords: &Keywords) -> Value {
    keywords.get(0).unwrap_or(Value::NIL)
}

rust_method!(nat_rust_converter_initialize, converter_initialize);
rust_method!(nat_rust_converter_convert, |env, receiver, args, _, _, ne| converter_convert(env, receiver, args.get(0), ne));
rust_method!(nat_rust_converter_finish, |env, receiver, _, _, _, ne| converter_finish(env, receiver, ne));
rust_method!(nat_rust_converter_inspect, |env, receiver, _, _, _, ne| converter_inspect(env, receiver, ne));
rust_method!(nat_rust_converter_source_encoding, |_, receiver, _, _, _, _| Ok(value(state_of(receiver).source)));
rust_method!(nat_rust_converter_destination_encoding, |_, receiver, _, _, _, _| Ok(value(state_of(receiver).destination)));
rust_method!(nat_rust_converter_replacement, |_, receiver, _, _, _, _| Ok(value(state_of(receiver).replacement)));
rust_method!(nat_rust_converter_set_replacement, |env, receiver, args, _, _, ne| {
    let replacement = coerce_value(env, args.get(0), ValueConversion::String, ne)?;
    state_of(receiver).replacement = pointer(replacement);
    Ok(replacement)
});
rust_method!(nat_rust_converter_primitive_convert, converter_primitive_convert);
rust_method!(nat_rust_converter_primitive_errinfo, |env, receiver, _, _, _, ne| converter_primitive_errinfo(env, receiver, ne));
rust_method!(nat_rust_converter_convpath, |env, receiver, _, _, _, ne| {
    let state = state_of(receiver);
    conversion_path(env, state.source, state.destination, state.flags, ne)
});
rust_method!(nat_rust_converter_putback, |env, receiver, args, _, _, ne| converter_putback(env, receiver, args, ne));
rust_method!(nat_rust_converter_last_error, |env, receiver, _, _, _, ne| converter_last_error(env, receiver, ne));
rust_method!(nat_rust_converter_insert_output, |env, receiver, args, _, _, ne| converter_insert_output(env, receiver, args.get(0), ne));
rust_method!(nat_rust_converter_asciicompat_encoding, |env, _, args, _, _, ne| asciicompat_encoding(env, args.get(0), ne));
rust_method!(nat_rust_converter_search_convpath, search_convpath);
rust_method!(nat_rust_string_encode, |env, receiver, args, keywords, _, ne| {
    let copy = unsafe { crate::object::duplicate_value(env, receiver, ne) }?;
    encode_in_place(env, copy, optional(&args, 0), optional(&args, 1), keyword_hash(&keywords), ne)
});
rust_method!(nat_rust_string_encode_bang, |env, receiver, args, keywords, _, ne| {
    encode_in_place(env, receiver, optional(&args, 0), optional(&args, 1), keyword_hash(&keywords), ne)
});

/// String#encode for native callers. Absent encodings are null.
///
/// # Safety
///
/// The environment and values are live. Both outcome slots are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_string_encode_operation(
    env: *mut c_void, string: Value, destination: Value, has_destination: bool, ne: Ne, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let copy = unsafe { crate::object::duplicate_value(env, string, ne) }?;
        encode_in_place(env, copy, if has_destination { Some(destination) } else { None }, None, Value::NIL, ne)
    })();
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// An Encoding::Converter is an object header followed by its ConverterState.
// Rust lays the object out itself; there's no C++ class.
const CONVERTER_STATE_OFFSET: usize = 48;
const CONVERTER_SIZE: usize = CONVERTER_STATE_OFFSET + core::mem::size_of::<ConverterState>();

unsafe fn converter_state(converter: Value) -> *mut ConverterState {
    (converter.to_bits() as *const u8).wrapping_add(CONVERTER_STATE_OFFSET) as *mut ConverterState
}

/// Encoding::Converter.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_converter(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::ENCODING_CONVERTER, CONVERTER_SIZE, native_exception)
        .map(|cell| {
            let state = cell.wrapping_add(CONVERTER_STATE_OFFSET).cast::<ConverterState>();
            unsafe {
                (*state).error_codepoint = -1;
                // source_buffer_empty
                (*state).last_result = 3;
            }
            Value::from_bits(cell as u64)
        });
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = unsafe { &*object.cast::<u8>().wrapping_add(CONVERTER_STATE_OFFSET).cast::<ConverterState>() };
    let children = [
        state.source, state.destination, state.replacement, state.input_buffer, state.output_buffer, state.error_bytes,
        state.readagain, state.last_readagain, state.error_source, state.error_destination,
    ];
    let mut index = 0;
    while let Some(child) = children.get(index) {
        let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(*child as u64), native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}
