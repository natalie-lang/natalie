// Encoding::Converter and String#encode, built on the transcoding loop in
// transcode.rs.

use super::transcode::{
    transcode, transcode_directly, ConvertRequest, ConvertResult, ConvertState, DirectOutcome, AFTER_OUTPUT, CRLF_NEWLINE, CR_NEWLINE,
    DECODE_ERROR, INVALID_REPLACE, LF_NEWLINE, NO_ERROR, PARTIAL_INPUT, UNDEF_REPLACE, UNIVERSAL_NEWLINE, XML_ATTR_CONTENT, XML_TEXT,
};
use crate::object::Gc;
use crate::{
    byte_buffer::{ByteResult, Bytes},
    integer_methods::integer_error,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments, top_level_constant,
    value::{coerce_value, intern_method_name, ValueConversion},
    ArrayObject, RubyResult, Value,
};
use core::ffi::{c_void, CStr};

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
#[derive(Clone, Copy)]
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

fn pointer(value: Value) -> *mut c_void {
    value.to_bits() as *mut c_void
}

fn value(pointer: *mut c_void) -> Value {
    if pointer.is_null() {
        Value::NIL
    } else {
        Value::from_bits(pointer as u64)
    }
}

// Converter state is copied in and out under the GC lock, so threads sharing
// a Converter can't tear it.
fn converter_state(converter: Value) -> ConverterState {
    let _lock = crate::gc::GcLock::new();
    unsafe { *converter_state_slot(converter) }
}

// Changes a Converter's state under the GC lock. `change` must not allocate
// on the Ruby heap or run Ruby code.
fn update_converter(converter: Value, change: impl FnOnce(&mut ConverterState)) {
    let _lock = crate::gc::GcLock::new();
    change(unsafe { &mut *converter_state_slot(converter) });
}

fn encoding_object(number: usize) -> *mut c_void {
    crate::encoding::nat_rust_encoding_object(number)
}

fn number_of(encoding: *mut c_void) -> usize {
    crate::string_object::encoding_number(encoding)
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

fn read_string(string: *mut c_void, output: &mut Bytes) -> ByteResult<()> {
    if !string.is_null() {
        crate::string_object::with_string_bytes(string, |bytes| output.extend(bytes))?;
    }
    Ok(())
}

fn string_length(string: *mut c_void) -> usize {
    if string.is_null() {
        0
    } else {
        crate::string_object::string_length_at(string)
    }
}

fn new_string(bytes: &[u8], encoding: *mut c_void) -> RubyResult<Value> {
    crate::string_object::string_from_slice(bytes, encoding)
}

/// A filename must remain usable even if the internal encoding cannot represent it.
pub(crate) fn external_string(bytes: &[u8], source: *mut c_void) -> RubyResult<Value> {
    if number_of(source) == US_ASCII && !bytes.is_ascii() {
        return new_string(bytes, encoding_object(BINARY));
    }
    let internal = super::nat_rust_default_internal_encoding();
    if !internal.is_null() && internal != source {
        let mut converted = Bytes::new();
        let mut marker = 0;
        let result = transcode_directly(number_of(source), number_of(internal), bytes, &mut converted, &mut marker)?;
        if matches!(result, DirectOutcome::Converted) {
            return new_string(&converted, internal);
        }
    }
    new_string(bytes, source)
}

fn store(bytes: &[u8]) -> RubyResult<*mut c_void> {
    if bytes.is_empty() {
        return Ok(core::ptr::null_mut());
    }
    Ok(pointer(new_string(bytes, encoding_object(BINARY))?))
}

fn replace_contents(env: crate::env::EnvRef, string: Value, result: Value) -> RubyResult<()> {
    crate::string_object::nat_rust_replace_string_contents(env, pointer(string), pointer(result)).map(|_| ())
}

// An encoding the way Encoding.find looks one up, or only by name; null when
// there is none.
fn find_encoding(env: crate::env::EnvRef, encoding: Value, by_name: bool) -> RubyResult<*mut c_void> {
    if crate::object::is_encoding(encoding) {
        return Ok(encoding.to_bits() as *mut c_void);
    }
    if by_name {
        let name = crate::value::coerce_value(env, encoding, crate::value::ValueConversion::String)?;
        let name = name.to_bits() as *mut c_void;
        let span_copy = crate::string_object::string_to_vec(name);
        return Ok(crate::encoding::encoding_named(&span_copy));
    }
    let found = crate::encoding::find_encoding(env, encoding)?;
    Ok(if crate::object::is_encoding(found) { found.to_bits() as *mut c_void } else { core::ptr::null_mut() })
}

fn symbol(name: &CStr) -> RubyResult<Value> {
    intern_method_name(name)
}

fn is_symbol(value: Value, name: &CStr) -> RubyResult<bool> {
    Ok(value.to_bits() == symbol(name)?.to_bits())
}

fn option(env: crate::env::EnvRef, hash: Value, name: &CStr, remove: bool) -> RubyResult<Value> {
    let method = if remove { c"delete" } else { c"[]" };
    send_with_arguments(env, hash, method, &[symbol(name)?])
}

fn integer(env: crate::env::EnvRef, value: Value) -> RubyResult<i64> {
    let value = coerce_value(env, value, ValueConversion::Integer)?;
    Ok(value.as_fixnum().unwrap_or(i64::MAX))
}

fn text(message: &CStr) -> RubyResult<Value> {
    crate::format_start(message)
}

fn push(env: crate::env::EnvRef, message: Value, part: Value) -> RubyResult<()> {
    send_with_arguments(env, message, c"<<", &[part]).map(|_| ())
}

fn push_text(env: crate::env::EnvRef, message: Value, part: &CStr) -> RubyResult<()> {
    push(env, message, text(part)?)
}

fn name_of(env: crate::env::EnvRef, encoding: *mut c_void) -> RubyResult<Value> {
    if encoding.is_null() {
        return text(c"");
    }
    send_with_arguments(env, value(encoding), c"to_s", &[])
}

fn ascii_name(env: crate::env::EnvRef, encoding: *mut c_void) -> RubyResult<Value> {
    let name = pointer(name_of(env, encoding)?);
    let mut bytes = Bytes::new();
    read_string(name, &mut bytes)?;
    new_string(&bytes, encoding_object(US_ASCII))
}

fn hex(env: crate::env::EnvRef, codepoint: i64) -> RubyResult<Value> {
    let digits = send_with_arguments(env, Value::from_fixnum(codepoint), c"to_s", &[Value::from_fixnum(16)])?;
    send_with_arguments(env, digits, c"upcase", &[])
}

fn encoding_class(env: crate::env::EnvRef, name: &CStr) -> RubyResult<Value> {
    let encoding = top_level_constant(env, c"Encoding")?;
    send_with_arguments(env, encoding, c"const_get", &[symbol(name)?])
}

fn new_exception(env: crate::env::EnvRef, class: &CStr, message: Value) -> RubyResult<Value> {
    let class = encoding_class(env, class)?;
    send_with_arguments(env, class, c"new", &[message])
}

fn raise<T>(env: crate::env::EnvRef, class: &CStr, message: Value) -> RubyResult<T> {
    let exception = new_exception(env, class, message)?;
    crate::env::raise_exception(env, exception)?;
    crate::abort()
}

// "invalid byte sequence in X" or "incomplete byte sequence on X".
fn byte_sequence_message(env: crate::env::EnvRef, prefix: &CStr, encoding: *mut c_void) -> RubyResult<Value> {
    let message = text(prefix)?;
    push(env, message, name_of(env, encoding)?)?;
    Ok(message)
}

// "U+XXXX from X to Y".
fn undefined_message(env: crate::env::EnvRef, codepoint: i64, source: *mut c_void, destination: *mut c_void) -> RubyResult<Value> {
    let message = text(c"U+")?;
    push(env, message, hex(env, codepoint)?)?;
    push_text(env, message, c" from ")?;
    push(env, message, name_of(env, source)?)?;
    push_text(env, message, c" to ")?;
    push(env, message, name_of(env, destination)?)?;
    Ok(message)
}

fn converter_not_found<T>(env: crate::env::EnvRef, source: Value, destination: Value) -> RubyResult<T> {
    let message = text(c"code converter not found (")?;
    push(env, message, send_with_arguments(env, source, c"to_s", &[])?)?;
    push_text(env, message, c" to ")?;
    push(env, message, send_with_arguments(env, destination, c"to_s", &[])?)?;
    push_text(env, message, c")")?;
    raise(env, c"ConverterNotFoundError", message)
}

fn unimplemented<T>(env: crate::env::EnvRef, marker: i64) -> RubyResult<T> {
    let message = if marker == super::single_byte::EBCDIC {
        c"Conversion of EBCDIC not implemented"
    } else {
        c"Conversion above Unicode Basic Latin (0x00..0x7F) not implemented"
    };
    integer_error(env, c"NotImplementedError", message)
}

fn default_replacement(destination: usize) -> RubyResult<*mut c_void> {
    let replacement = match destination {
        UTF_8 | UTF_16LE | UTF_16BE | UTF_16 | UTF_32LE | UTF_32BE | UTF_32 => new_string(b"\xEF\xBF\xBD", encoding_object(UTF_8))?,
        _ => new_string(b"?", encoding_object(US_ASCII))?,
    };
    Ok(pointer(replacement))
}

// Converts a whole string to the converter's output encoding, without
// decorators or replacement.
fn transcode_string(env: crate::env::EnvRef, converter: Value, string: *mut c_void) -> RubyResult<Result<Bytes, DirectOutcome>> {
    let source = number_of(crate::string_object::string_encoding(string));
    let destination = output_encoding(number_of(converter_state(converter).destination));
    let mut input = Bytes::new();
    read_string(string, &mut input)?;
    if source == destination {
        return Ok(Ok(input));
    }
    let mut output = Bytes::new();
    let mut marker = 0;
    match transcode_directly(source, destination, &input, &mut output, &mut marker)? {
        DirectOutcome::Converted => Ok(Ok(output)),
        DirectOutcome::Unimplemented => unimplemented(env, marker),
        outcome => Ok(Err(outcome)),
    }
}

fn transcode_to_destination(env: crate::env::EnvRef, converter: Value, string: *mut c_void) -> RubyResult<Bytes> {
    match transcode_string(env, converter, string)? {
        Ok(output) => Ok(output),
        Err(DirectOutcome::InvalidByteSequence) => raise(env, c"UndefinedConversionError", text(c"invalid byte sequence")?),
        Err(_) => raise(env, c"UndefinedConversionError", text(c"undefined conversion")?),
    }
}

fn convert(
    env: crate::env::EnvRef,
    converter: Value,
    input: &Bytes,
    position: &mut usize,
    output: &mut Bytes,
    convert_flags: i32,
    max_output: isize,
) -> RubyResult<ConvertResult> {
    let mut state = converter_state(converter);
    state.error_bytes = core::ptr::null_mut();
    state.readagain = core::ptr::null_mut();
    state.last_readagain = core::ptr::null_mut();
    state.error_codepoint = -1;
    state.error_source = core::ptr::null_mut();
    state.error_destination = core::ptr::null_mut();
    update_converter(converter, |s| {
        s.error_bytes = state.error_bytes;
        s.readagain = state.readagain;
        s.last_readagain = state.last_readagain;
        s.error_codepoint = state.error_codepoint;
        s.error_source = state.error_source;
        s.error_destination = state.error_destination;
    });
    read_string(state.output_buffer, output)?;
    state.output_buffer = core::ptr::null_mut();
    update_converter(converter, |s| s.output_buffer = state.output_buffer);
    if state.needs_bom {
        if number_of(state.destination) == UTF_16 {
            output.extend(&[0xFE, 0xFF])?;
        } else {
            output.extend(&[0, 0, 0xFE, 0xFF])?;
        }
        state.needs_bom = false;
        update_converter(converter, |s| s.needs_bom = state.needs_bom);
    }
    let replacement = if state.replacement.is_null() { Bytes::new() } else { transcode_to_destination(env, converter, state.replacement)? };
    let state = converter_state(converter);
    let request = ConvertRequest {
        source: number_of(state.source),
        destination: output_encoding(number_of(state.destination)),
        flags: state.flags,
        convert_flags,
        input,
        output,
        max_output,
        replacement: &replacement,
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
    let result = transcode(request, position, &mut outcome)?;
    if result == ConvertResult::Unimplemented {
        return unimplemented(env, outcome.marker);
    }
    if outcome.error_phase != NO_ERROR {
        let bytes = store(input.get(outcome.error_start..outcome.error_start.wrapping_add(outcome.error_length)).unwrap_or(&[]))?;
        let mut state = converter_state(converter);
        state.error_bytes = bytes;
        update_converter(converter, |s| s.error_bytes = state.error_bytes);
        let utf8 = encoding_object(UTF_8);
        let source_is_utf8 = number_of(state.source) == UTF_8;
        if outcome.error_phase == DECODE_ERROR {
            state.error_source = state.source;
            state.error_destination = if source_is_utf8 { state.destination } else { utf8 };
            update_converter(converter, |s| {
                s.error_source = state.error_source;
                s.error_destination = state.error_destination;
            });
        } else {
            state.error_source = if source_is_utf8 { state.source } else { utf8 };
            state.error_destination = state.destination;
            update_converter(converter, |s| {
                s.error_source = state.error_source;
                s.error_destination = state.error_destination;
            });
        }
    }
    update_converter(converter, |s| s.error_codepoint = outcome.error_codepoint);
    if outcome.readagain_length > 0 {
        let bytes =
            store(input.get(outcome.readagain_start..outcome.readagain_start.wrapping_add(outcome.readagain_length)).unwrap_or(&[]))?;
        let mut state = converter_state(converter);
        state.readagain = bytes;
        state.last_readagain = bytes;
        update_converter(converter, |s| {
            s.readagain = state.readagain;
            s.last_readagain = state.last_readagain;
        });
    }
    if outcome.pending_length > 0 {
        let mut buffer = Bytes::new();
        read_string(converter_state(converter).output_buffer, &mut buffer)?;
        buffer.extend(&outcome.pending[..outcome.pending_length.min(4)])?;
        let value = store(&buffer)?;
        update_converter(converter, |s| s.output_buffer = value);
    }
    update_converter(converter, |s| {
        s.last_result = result as i32;
        if result == ConvertResult::SourceBufferEmpty && outcome.error_phase == DECODE_ERROR {
            s.input_buffer = s.error_bytes;
        }
    });
    Ok(result)
}

fn result_symbol(result: i32) -> RubyResult<Value> {
    let name = match result {
        0 => c"invalid_byte_sequence",
        1 => c"undefined_conversion",
        2 => c"destination_buffer_full",
        3 => c"source_buffer_empty",
        4 => c"finished",
        5 => c"after_output",
        _ => c"incomplete_input",
    };
    symbol(name)
}

fn truthy_option(env: crate::env::EnvRef, hash: Value, name: &CStr, remove: bool) -> RubyResult<bool> {
    Ok(option(env, hash, name, remove)?.is_truthy())
}

fn newline_flags(env: crate::env::EnvRef, hash: Value, remove: bool) -> RubyResult<i32> {
    let mut flags = 0;
    if truthy_option(env, hash, c"universal_newline", remove)? {
        flags |= UNIVERSAL_NEWLINE;
    }
    if truthy_option(env, hash, c"crlf_newline", remove)? {
        flags |= CRLF_NEWLINE;
    }
    if truthy_option(env, hash, c"cr_newline", remove)? {
        flags |= CR_NEWLINE;
    }
    if truthy_option(env, hash, c"lf_newline", remove)? {
        flags |= LF_NEWLINE;
    }
    Ok(flags)
}

fn replace_flags(env: crate::env::EnvRef, hash: Value, remove: bool) -> RubyResult<i32> {
    let mut flags = 0;
    if is_symbol(option(env, hash, c"invalid", remove)?, c"replace")? {
        flags |= INVALID_REPLACE;
    }
    if is_symbol(option(env, hash, c"undef", remove)?, c"replace")? {
        flags |= UNDEF_REPLACE;
    }
    Ok(flags)
}

// Encoding::Converter.new's option hash.
fn converter_options(env: crate::env::EnvRef, hash: Value, flags: &mut i32, replacement: &mut *mut c_void) -> RubyResult<()> {
    *flags |= replace_flags(env, hash, false)?;
    let replace = option(env, hash, c"replace", false)?;
    if !replace.is_nil() {
        *replacement = pointer(coerce_value(env, replace, ValueConversion::String)?);
    }
    let newline = option(env, hash, c"newline", false)?;
    if is_symbol(newline, c"universal")? {
        *flags |= UNIVERSAL_NEWLINE;
    } else if is_symbol(newline, c"crlf")? {
        *flags |= CRLF_NEWLINE;
    } else if is_symbol(newline, c"cr")? {
        *flags |= CR_NEWLINE;
    } else if is_symbol(newline, c"lf")? {
        *flags |= LF_NEWLINE;
    }
    let xml = option(env, hash, c"xml", false)?;
    if is_symbol(xml, c"text")? {
        *flags |= XML_TEXT;
    } else if is_symbol(xml, c"attr")? {
        *flags |= XML_ATTR_CONTENT;
    }
    *flags |= newline_flags(env, hash, false)?;
    Ok(())
}

#[no_mangle]
extern "C" fn nat_cext_econv_prepare_options(env: crate::env::EnvRef, options: Value, flags: &mut i32, payload: &mut u64) -> crate::Status {
    let mut replacement = core::ptr::null_mut();
    crate::write_value_outcome(converter_options(env, options, flags, &mut replacement).map(|()| Value::NIL), payload)
}

fn configure(converter: Value, source: *mut c_void, destination: *mut c_void, flags: i32, replacement: *mut c_void) -> RubyResult<()> {
    let replacement = if replacement.is_null() { default_replacement(number_of(destination))? } else { replacement };
    let mut state = converter_state(converter);
    state.source = source;
    state.destination = destination;
    state.flags = flags;
    state.replacement = replacement;
    state.needs_bom = matches!(number_of(destination), UTF_16 | UTF_32);
    update_converter(converter, |s| {
        s.source = state.source;
        s.destination = state.destination;
        s.flags = state.flags;
        s.replacement = state.replacement;
        s.needs_bom = state.needs_bom;
    });
    Ok(())
}

fn converter_initialize(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    _: crate::Block<'_>,
) -> RubyResult<Value> {
    let source = find_encoding(env, args.get(0), false)?;
    let destination = find_encoding(env, args.get(1), false)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, args.get(0), args.get(1));
    }
    let mut flags = 0;
    let mut replacement = core::ptr::null_mut();
    if args.len() > 2 {
        let option = args.get(2);
        if crate::object::is_integer(option) {
            flags = integer(env, option)? as i32;
        } else {
            let hash = coerce_value(env, option, ValueConversion::Hash)?;
            converter_options(env, hash, &mut flags, &mut replacement)?;
        }
    }
    if let Some(kwargs) = keywords.get(0) {
        if !kwargs.is_nil() {
            converter_options(env, kwargs, &mut flags, &mut replacement)?;
        }
    }
    if source == destination && flags == 0 {
        return converter_not_found(env, value(source), value(destination));
    }
    configure(receiver, source, destination, flags, replacement)?;
    Ok(Value::NIL)
}

fn converter_convert(env: crate::env::EnvRef, receiver: Value, source: Value) -> RubyResult<Value> {
    if converter_state(receiver).finished {
        return integer_error(env, c"ArgumentError", c"converter already finished");
    }
    let source = coerce_value(env, source, ValueConversion::String)?;
    let mut input = Bytes::new();
    let mut state = converter_state(receiver);
    read_string(state.input_buffer, &mut input)?;
    state.input_buffer = core::ptr::null_mut();
    update_converter(receiver, |s| s.input_buffer = state.input_buffer);
    read_string(pointer(source), &mut input)?;
    let mut output = Bytes::new();
    let mut position = 0;
    let result = convert(env, receiver, &input, &mut position, &mut output, PARTIAL_INPUT, -1)?;
    let state = converter_state(receiver);
    match result {
        ConvertResult::UndefinedConversion => {
            let message = undefined_message(env, state.error_codepoint, state.source, state.destination)?;
            raise(env, c"UndefinedConversionError", message)
        }
        ConvertResult::InvalidByteSequence => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", state.source)?;
            raise(env, c"InvalidByteSequenceError", message)
        }
        _ => new_string(&output, converter_state(receiver).destination),
    }
}

fn converter_finish(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let mut state = converter_state(receiver);
    state.finished = true;
    update_converter(receiver, |s| s.finished = state.finished);
    if !state.input_buffer.is_null() {
        let mut input = Bytes::new();
        read_string(state.input_buffer, &mut input)?;
        let mut output = Bytes::new();
        let mut position = 0;
        let result = convert(env, receiver, &input, &mut position, &mut output, 0, -1)?;
        let mut state = converter_state(receiver);
        state.input_buffer = core::ptr::null_mut();
        update_converter(receiver, |s| s.input_buffer = state.input_buffer);
        if result == ConvertResult::IncompleteInput {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", state.source)?;
            return raise(env, c"InvalidByteSequenceError", message);
        }
        if output.len() > 0 {
            return new_string(&output, state.destination);
        }
    }
    new_string(&[], converter_state(receiver).destination)
}

fn converter_inspect(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = converter_state(receiver);
    let message = text(c"#<Encoding::Converter: ")?;
    push(env, message, name_of(env, state.source)?)?;
    push_text(env, message, c" to ")?;
    push(env, message, name_of(env, state.destination)?)?;
    push_text(env, message, c">")?;
    Ok(message)
}

fn converter_primitive_convert(
    env: crate::env::EnvRef,
    receiver: Value,
    args: MethodArgs,
    keywords: Keywords,
    _: crate::Block<'_>,
) -> RubyResult<Value> {
    let destination = coerce_value(env, args.get(1), ValueConversion::String)?;
    crate::assert_not_frozen(env, destination)?;
    let offset = if args.len() > 2 && !args.get(2).is_nil() { integer(env, args.get(2))? } else { -1 };
    let max_output = if args.len() > 3 && !args.get(3).is_nil() { integer(env, args.get(3))? as isize } else { -1 };
    let mut convert_flags = 0;
    if let Some(kwargs) = keywords.get(0) {
        if !kwargs.is_nil() {
            if truthy_option(env, kwargs, c"partial_input", false)? {
                convert_flags |= PARTIAL_INPUT;
            }
            if truthy_option(env, kwargs, c"after_output", false)? {
                convert_flags |= AFTER_OUTPUT;
            }
        }
    }
    if offset >= 0 {
        if offset as usize > string_length(pointer(destination)) {
            return integer_error(env, c"ArgumentError", c"destination byteoffset is too big");
        }
        crate::string_object::nat_rust_truncate_string(pointer(destination), offset as usize);
    }
    // Retry bytes and an incomplete character from the previous call were
    // already consumed from the caller's source buffer.
    let mut input = Bytes::new();
    let state = converter_state(receiver);
    read_string(state.readagain, &mut input)?;
    read_string(state.input_buffer, &mut input)?;
    let buffered_length = input.len();
    update_converter(receiver, |s| {
        s.readagain = core::ptr::null_mut();
        s.input_buffer = core::ptr::null_mut();
    });
    let source = if args.get(0).is_nil() { None } else { Some(coerce_value(env, args.get(0), ValueConversion::String)?) };
    if let Some(source) = source {
        read_string(pointer(source), &mut input)?;
    }
    let mut output = Bytes::new();
    let mut position = 0;
    let result = convert(env, receiver, &input, &mut position, &mut output, convert_flags, max_output)?;
    if let Some(source) = source {
        let consumed = position.saturating_sub(buffered_length);
        if consumed > 0 {
            let length = string_length(pointer(source));
            let mut rest = Bytes::new();
            if consumed < length {
                rest.extend(&crate::string_object::string_to_vec(pointer(source)).get(consumed..).unwrap_or(&[]))?;
            }
            let remaining = new_string(&rest, crate::string_object::string_encoding(pointer(source)))?;
            replace_contents(env, source, remaining)?;
        }
    }
    let mut content = Bytes::new();
    read_string(pointer(destination), &mut content)?;
    let limit = if max_output >= 0 && output.len() > max_output as usize { max_output as usize } else { output.len() };
    content.extend(&output[..limit])?;
    if limit < output.len() {
        let value = store(output.get(limit..).unwrap_or(&[]))?;
        update_converter(receiver, |s| s.output_buffer = value);
    }
    let updated = new_string(&content, converter_state(receiver).destination)?;
    replace_contents(env, destination, updated)?;
    result_symbol(result as i32)
}

fn array(env: crate::env::EnvRef, values: &[Value]) -> RubyResult<Value> {
    let (_, array) = Gc::<ArrayObject>::create(values.len())?;
    let mut index = 0;
    while let Some(&item) = values.get(index) {
        push(env, array, item)?;
        index = index.wrapping_add(1);
    }
    Ok(array)
}

fn converter_primitive_errinfo(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = converter_state(receiver);
    let result = result_symbol(state.last_result)?;
    if !matches!(state.last_result, 0 | 1 | 6) {
        return array(env, &[result, Value::NIL, Value::NIL, Value::NIL, Value::NIL]);
    }
    let source = ascii_name(env, state.error_source)?;
    let destination = ascii_name(env, state.error_destination)?;
    let binary = |string: *mut c_void| {
        let mut bytes = Bytes::new();
        read_string(string, &mut bytes)?;
        new_string(&bytes, encoding_object(BINARY))
    };
    let error_bytes = binary(converter_state(receiver).error_bytes)?;
    let readagain = binary(converter_state(receiver).last_readagain)?;
    array(env, &[result, source, destination, error_bytes, readagain])
}

fn conversion_path(env: crate::env::EnvRef, source: *mut c_void, destination: *mut c_void, flags: i32) -> RubyResult<Value> {
    let (_, path) = Gc::<ArrayObject>::create(2)?;
    if number_of(source) == UTF_8 || number_of(destination) == UTF_8 || source == destination {
        push(env, path, array(env, &[value(source), value(destination)])?)?;
    } else {
        let utf8 = value(encoding_object(UTF_8));
        push(env, path, array(env, &[value(source), utf8])?)?;
        push(env, path, array(env, &[utf8, value(destination)])?)?;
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
            let decorator = text(name)?;
            send_with_arguments(env, decorator, c"force_encoding", &[value(encoding_object(US_ASCII))])?;
            push(env, path, decorator)?;
        }
        index = index.wrapping_add(1);
    }
    Ok(path)
}

fn converter_putback(env: crate::env::EnvRef, receiver: Value, args: MethodArgs) -> RubyResult<Value> {
    let total = string_length(converter_state(receiver).readagain);
    let mut count = total;
    if args.len() > 0 && !args.get(0).is_nil() {
        let limit = integer(env, args.get(0))?;
        if limit >= 0 && (limit as usize) < count {
            count = limit as usize;
        }
    }
    let mut bytes = Bytes::new();
    read_string(converter_state(receiver).readagain, &mut bytes)?;
    let result = new_string(bytes.get(..count).unwrap_or(&bytes), converter_state(receiver).source)?;
    if count > 0 {
        let rest = store(bytes.get(count..total).unwrap_or(&[]))?;
        update_converter(receiver, |s| s.readagain = rest);
    }
    Ok(result)
}

fn converter_last_error(env: crate::env::EnvRef, receiver: Value) -> RubyResult<Value> {
    let state = converter_state(receiver);
    match state.last_result {
        0 => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", state.error_source)?;
            new_exception(env, c"InvalidByteSequenceError", message)
        }
        6 => {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", state.error_source)?;
            new_exception(env, c"InvalidByteSequenceError", message)
        }
        1 => {
            let message = undefined_message(env, state.error_codepoint, state.error_source, state.error_destination)?;
            new_exception(env, c"UndefinedConversionError", message)
        }
        _ => Ok(Value::NIL),
    }
}

fn insert_output(env: crate::env::EnvRef, converter: Value, string: Value) -> RubyResult<Result<(), DirectOutcome>> {
    let string = coerce_value(env, string, ValueConversion::String)?;
    let bytes = match transcode_string(env, converter, pointer(string))? {
        Ok(bytes) => bytes,
        Err(outcome) => return Ok(Err(outcome)),
    };
    let mut buffer = Bytes::new();
    read_string(converter_state(converter).output_buffer, &mut buffer)?;
    buffer.extend(&bytes)?;
    let value = store(&buffer)?;
    update_converter(converter, |s| s.output_buffer = value);
    Ok(Ok(()))
}

fn converter_insert_output(env: crate::env::EnvRef, receiver: Value, string: Value) -> RubyResult<Value> {
    match insert_output(env, receiver, string)? {
        Ok(()) => Ok(Value::NIL),
        Err(DirectOutcome::InvalidByteSequence) => raise(env, c"UndefinedConversionError", text(c"invalid byte sequence")?),
        Err(_) => raise(env, c"UndefinedConversionError", text(c"undefined conversion")?),
    }
}

fn asciicompat_encoding(env: crate::env::EnvRef, encoding: Value) -> RubyResult<Value> {
    let encoding = find_encoding(env, encoding, true)?;
    if encoding.is_null() || is_ascii_compatible(encoding) {
        return Ok(Value::NIL);
    }
    Ok(value(encoding_object(UTF_8)))
}

fn search_convpath(env: crate::env::EnvRef, _: Value, args: MethodArgs, keywords: Keywords, _: crate::Block<'_>) -> RubyResult<Value> {
    let source = find_encoding(env, args.get(0), false)?;
    let destination = find_encoding(env, args.get(1), false)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, args.get(0), args.get(1));
    }
    let flags = match keywords.get(0) {
        Some(kwargs) if !kwargs.is_nil() => newline_flags(env, kwargs, false)?,
        _ => 0,
    };
    conversion_path(env, source, destination, flags)
}

struct EncodeOptions {
    flags: i32,
    xml_attr_quote: bool,
    replacement: *mut c_void,
    fallback: Value,
}

fn encode_options(env: crate::env::EnvRef, kwargs: Value, destination: Value) -> RubyResult<EncodeOptions> {
    let mut options = EncodeOptions { flags: 0, xml_attr_quote: false, replacement: core::ptr::null_mut(), fallback: Value::NIL };
    if kwargs.is_nil() {
        return Ok(options);
    }
    let kwargs = send_with_arguments(env, kwargs, c"dup", &[])?;
    options.flags |= replace_flags(env, kwargs, true)?;
    let replace = option(env, kwargs, c"replace", true)?;
    if !replace.is_nil() {
        let replace = coerce_value(env, replace, ValueConversion::String)?;
        let copy = crate::object::duplicate_value(env, replace)?;
        options.replacement = pointer(encode_in_place(env, copy, Some(destination), None, Value::NIL)?);
    }
    let xml = option(env, kwargs, c"xml", true)?;
    if !xml.is_nil() {
        if is_symbol(xml, c"attr")? {
            options.flags |= XML_ATTR_CONTENT;
            options.xml_attr_quote = true;
        } else if is_symbol(xml, c"text")? {
            options.flags |= XML_TEXT;
        } else {
            let message = crate::format_start(c"unexpected value for xml option: ")?;
            push(env, message, send_with_arguments(env, xml, c"inspect", &[])?)?;
            let class = top_level_constant(env, c"ArgumentError")?;
            let exception = send_with_arguments(env, class, c"new", &[message])?;
            crate::env::raise_exception(env, exception)?;
        }
    }
    options.flags |= newline_flags(env, kwargs, true)?;
    let fallback = option(env, kwargs, c"fallback", true)?;
    if !fallback.is_nil() {
        options.fallback = fallback;
    }
    crate::exception_object::nat_rust_ensure_no_extra_keywords(env, kwargs)?;
    Ok(options)
}

fn fallback_value(env: crate::env::EnvRef, fallback: Value, character: Value) -> RubyResult<Value> {
    if crate::responds_to(env, fallback, c"[]")? {
        return send_with_arguments(env, fallback, c"[]", &[character]);
    }
    if crate::responds_to(env, fallback, c"call")? {
        return send_with_arguments(env, fallback, c"call", &[character]);
    }
    Ok(Value::NIL)
}

// String#encode!(destination = Encoding.default_internal || UTF-8, source = encoding, **options).
fn encode_in_place(
    env: crate::env::EnvRef,
    string: Value,
    destination: Option<Value>,
    source: Option<Value>,
    kwargs: Value,
) -> RubyResult<Value> {
    crate::assert_not_frozen(env, string)?;
    let destination_value = destination.unwrap_or_else(|| {
        let internal = crate::encoding::nat_rust_converter_default_internal();
        value(if internal.is_null() { encoding_object(UTF_8) } else { internal })
    });
    let source_value = source.unwrap_or_else(|| value(crate::string_object::string_encoding(pointer(string))));
    let options = encode_options(env, kwargs, destination_value)?;
    let source = find_encoding(env, source_value, true)?;
    let destination = find_encoding(env, destination_value, true)?;
    if source.is_null() || destination.is_null() {
        return converter_not_found(env, source_value, destination_value);
    }
    if source == destination && options.flags == 0 {
        crate::string_object::nat_rust_set_string_encoding(pointer(string), destination);
        return Ok(string);
    }
    if number_of(source) == BINARY && number_of(destination) == BINARY {
        return Ok(string);
    }
    let class = encoding_class(env, c"Converter")?;
    let converter = send_with_arguments(env, class, c"allocate", &[])?;
    configure(converter, source, destination, options.flags, options.replacement)?;

    let mut output = Bytes::new();
    if options.xml_attr_quote {
        output.push(b'"')?;
    }
    let mut input = Bytes::new();
    read_string(pointer(string), &mut input)?;
    let mut position = 0;
    let mut result = convert(env, converter, &input, &mut position, &mut output, 0, -1)?;
    while result == ConvertResult::UndefinedConversion && !options.fallback.is_nil() {
        let mut bytes = [0u8; 4];
        let size = super::encode(number_of(source), converter_state(converter).error_codepoint, &mut bytes);
        let character = new_string(&bytes[..size.min(4)], source)?;
        let replacement = fallback_value(env, options.fallback, character)?;
        if replacement.is_nil() {
            break;
        }
        if insert_output(env, converter, replacement)?.is_err() {
            return integer_error(env, c"ArgumentError", c"too big fallback string");
        }
        result = convert(env, converter, &input, &mut position, &mut output, 0, -1)?;
    }
    match result {
        ConvertResult::InvalidByteSequence => {
            let message = byte_sequence_message(env, c"invalid byte sequence in ", source)?;
            return raise(env, c"InvalidByteSequenceError", message);
        }
        ConvertResult::UndefinedConversion => {
            let codepoint = converter_state(converter).error_codepoint;
            let message = if number_of(source) == UTF_8 {
                undefined_message(env, codepoint, source, destination)?
            } else {
                // "U+XXXX to Y in conversion from X to UTF-8 to Y".
                let message = text(c"U+")?;
                push(env, message, hex(env, codepoint)?)?;
                push_text(env, message, c" to ")?;
                push(env, message, name_of(env, destination)?)?;
                push_text(env, message, c" in conversion from ")?;
                push(env, message, name_of(env, source)?)?;
                push_text(env, message, c" to UTF-8 to ")?;
                push(env, message, name_of(env, destination)?)?;
                message
            };
            return raise(env, c"UndefinedConversionError", message);
        }
        ConvertResult::IncompleteInput => {
            let message = byte_sequence_message(env, c"incomplete byte sequence on ", source)?;
            return raise(env, c"InvalidByteSequenceError", message);
        }
        _ => {}
    }
    if options.xml_attr_quote {
        output.push(b'"')?;
    }
    let encoded = new_string(&output, destination)?;
    replace_contents(env, string, encoded)?;
    Ok(string)
}

fn optional(args: &MethodArgs, index: usize) -> Option<Value> {
    if index < args.len() {
        Some(args.get(index))
    } else {
        None
    }
}

fn keyword_hash(keywords: &Keywords) -> Value {
    keywords.get(0).unwrap_or(Value::NIL)
}

rust_method!(nat_rust_converter_initialize, converter_initialize);
rust_method!(nat_rust_converter_convert, |env, receiver, args, _, _| converter_convert(env, receiver, args.get(0)));
rust_method!(nat_rust_converter_finish, |env, receiver, _, _, _| converter_finish(env, receiver));
rust_method!(nat_rust_converter_inspect, |env, receiver, _, _, _| converter_inspect(env, receiver));
rust_method!(nat_rust_converter_source_encoding, |_, receiver, _, _, _| Ok(value(converter_state(receiver).source)));
rust_method!(nat_rust_converter_destination_encoding, |_, receiver, _, _, _| Ok(value(converter_state(receiver).destination)));
rust_method!(nat_rust_converter_replacement, |_, receiver, _, _, _| Ok(value(converter_state(receiver).replacement)));
rust_method!(nat_rust_converter_set_replacement, |env, receiver, args, _, _| {
    let replacement = coerce_value(env, args.get(0), ValueConversion::String)?;
    update_converter(receiver, |s| s.replacement = pointer(replacement));
    Ok(replacement)
});
rust_method!(nat_rust_converter_primitive_convert, converter_primitive_convert);
rust_method!(nat_rust_converter_primitive_errinfo, |env, receiver, _, _, _| converter_primitive_errinfo(env, receiver));
rust_method!(nat_rust_converter_convpath, |env, receiver, _, _, _| {
    let state = converter_state(receiver);
    conversion_path(env, state.source, state.destination, state.flags)
});
rust_method!(nat_rust_converter_putback, |env, receiver, args, _, _| converter_putback(env, receiver, args));
rust_method!(nat_rust_converter_last_error, |env, receiver, _, _, _| converter_last_error(env, receiver));
rust_method!(nat_rust_converter_insert_output, |env, receiver, args, _, _| converter_insert_output(env, receiver, args.get(0)));
rust_method!(nat_rust_converter_asciicompat_encoding, |env, _, args, _, _| asciicompat_encoding(env, args.get(0)));
rust_method!(nat_rust_converter_search_convpath, search_convpath);
rust_method!(nat_rust_string_encode, |env, receiver, args, keywords, _| {
    let copy = crate::object::duplicate_value(env, receiver)?;
    encode_in_place(env, copy, optional(&args, 0), optional(&args, 1), keyword_hash(&keywords))
});
rust_method!(nat_rust_string_encode_bang, |env, receiver, args, keywords, _| {
    encode_in_place(env, receiver, optional(&args, 0), optional(&args, 1), keyword_hash(&keywords))
});

// An Encoding::Converter is an object header followed by its ConverterState.
// Rust lays the object out itself; there's no C++ class.
const CONVERTER_STATE_OFFSET: usize = 48;
const CONVERTER_SIZE: usize = CONVERTER_STATE_OFFSET + core::mem::size_of::<ConverterState>();

// The state slot of a Converter; aborts for anything else.
fn converter_state_slot(converter: Value) -> *mut ConverterState {
    if !crate::object::has_object_type(converter, &[crate::object::ENCODING_CONVERTER]) {
        crate::abort();
    }
    (converter.to_bits() as *const u8).wrapping_add(CONVERTER_STATE_OFFSET) as *mut ConverterState
}

/// Encoding::Converter.allocate.
pub(crate) fn construct_converter(klass: Value) -> RubyResult<Value> {
    crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::ENCODING_CONVERTER, CONVERTER_SIZE).map(|cell| {
        let state = cell.wrapping_add(CONVERTER_STATE_OFFSET).cast::<ConverterState>();
        unsafe {
            (*state).error_codepoint = -1;
            // source_buffer_empty
            (*state).last_result = 3;
        }
        Value::from_bits(cell as u64)
    })
}

/// # Safety
///
/// `object` is a live Encoding::Converter cell and `visitor` comes from the collector.
pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void) {
    let state = unsafe { &*object.cast::<u8>().wrapping_add(CONVERTER_STATE_OFFSET).cast::<ConverterState>() };
    let children = [
        state.source,
        state.destination,
        state.replacement,
        state.input_buffer,
        state.output_buffer,
        state.error_bytes,
        state.readagain,
        state.last_readagain,
        state.error_source,
        state.error_destination,
    ];
    let mut index = 0;
    while let Some(child) = children.get(index) {
        unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(*child as u64)) };
        index = index.wrapping_add(1);
    }
}
