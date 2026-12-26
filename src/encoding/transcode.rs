// The transcoding loop behind Encoding::Converter and String#encode.
//
// Characters go through Unicode: the source character's codepoint maps to
// Unicode, then to the destination encoding. The converter in converter.rs
// keeps the buffers and error state; this loop reports what to record.

use crate::byte_buffer::{ByteResult, Bytes};

// The Encoding::Converter flag constants.
pub(super) const INVALID_REPLACE: i32 = 0x2;
pub(super) const UNDEF_REPLACE: i32 = 0x20;
pub(super) const UNIVERSAL_NEWLINE: i32 = 0x100;
pub(super) const CRLF_NEWLINE: i32 = 0x1000;
pub(super) const CR_NEWLINE: i32 = 0x2000;
pub(super) const LF_NEWLINE: i32 = 0x4000;
pub(super) const XML_TEXT: i32 = 0x8000;
pub(super) const XML_ATTR_CONTENT: i32 = 0x10000;
pub(super) const PARTIAL_INPUT: i32 = 0x20000;
pub(super) const AFTER_OUTPUT: i32 = 0x40000;

#[repr(i32)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ConvertResult {
    InvalidByteSequence = 0,
    UndefinedConversion = 1,
    DestinationBufferFull = 2,
    SourceBufferEmpty = 3,
    Finished = 4,
    AfterOutput = 5,
    IncompleteInput = 6,
    // An encoding reported an unimplemented mapping; the marker is in
    // `ConvertState::marker`.
    Unimplemented = 7,
}

pub(super) const NO_ERROR: u8 = 0;
pub(super) const DECODE_ERROR: u8 = 1;
const ENCODE_ERROR: u8 = 2;

pub(super) struct ConvertRequest {
    pub(super) source: usize,
    pub(super) destination: usize,
    pub(super) flags: i32,
    pub(super) convert_flags: i32,
    pub(super) input: *const u8,
    pub(super) input_length: usize,
    pub(super) output: *mut Bytes,
    pub(super) max_output: isize,
    pub(super) replacement: *const u8,
    pub(super) replacement_length: usize,
}

pub(super) struct ConvertState {
    pub(super) error_phase: u8,
    pub(super) error_start: usize,
    pub(super) error_length: usize,
    pub(super) error_codepoint: i64,
    pub(super) readagain_start: usize,
    pub(super) readagain_length: usize,
    pub(super) pending: [u8; 4],
    pub(super) pending_length: usize,
    pub(super) marker: i64,
}

pub(super) fn append(output: *mut Bytes, bytes: *const u8, length: usize) -> ByteResult<()> {
    let output = unsafe { &mut *output };
    let mut index: usize = 0;
    while index < length {
        output.push(unsafe { bytes.wrapping_add(index).read() })?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn append_text(output: *mut Bytes, text: &[u8]) -> ByteResult<()> {
    append(output, text.as_ptr(), text.len())?;
    Ok(())
}

// Writes `&#xHEX;` with uppercase digits.
fn append_numeric_entity(output: *mut Bytes, codepoint: i64) -> ByteResult<()> {
    let mut buffer = [0u8; 16];
    let mut digits = [0u8; 8];
    let mut count: usize = 0;
    let mut value = codepoint as u32;
    loop {
        let digit = (value & 0xF) as u8;
        if let Some(slot) = digits.get_mut(count) {
            *slot = if digit < 10 { b'0'.wrapping_add(digit) } else { b'A'.wrapping_add(digit).wrapping_sub(10) };
        }
        count = count.wrapping_add(1);
        value >>= 4;
        if value == 0 {
            break;
        }
    }
    let mut length: usize = 0;
    let mut push = |byte: u8| {
        if let Some(slot) = buffer.get_mut(length) {
            *slot = byte;
        }
        length = length.wrapping_add(1);
    };
    push(b'&');
    push(b'#');
    push(b'x');
    while count > 0 {
        count = count.wrapping_sub(1);
        push(digits.get(count).copied().unwrap_or(b'0'));
    }
    push(b';');
    append(output, buffer.as_ptr(), length)?;
    Ok(())
}

fn is_marker(value: i64) -> bool {
    value == super::single_byte::UNMAPPED || value == super::single_byte::EBCDIC
}

/// # Safety
///
/// The request describes readable input and replacement bytes and a live
/// output buffer. `position` and `state` are writable.
unsafe fn convert(request: &ConvertRequest, position: &mut usize, state: &mut ConvertState) -> ByteResult<ConvertResult> {
    let ConvertRequest { source, destination, flags, convert_flags, input, input_length, output, .. } = *request;
    let input = unsafe { super::raw_slice(input, input_length) };
    let replace = || append(output, request.replacement, request.replacement_length);
    let record = |state: &mut ConvertState, phase: u8, start: usize, length: usize| {
        state.error_phase = phase;
        state.error_start = start;
        state.error_length = length;
    };

    while *position < input_length {
        let start = *position;
        let decoded = super::next_codepoint(source, input, input_length, position);
        if decoded.length == 0 {
            break;
        }
        if !decoded.valid || decoded.codepoint < 0 {
            let expected = super::expected_byte_count(source, input, input_length, start) as usize;
            record(state, DECODE_ERROR, start, decoded.length);
            if expected > decoded.length && *position >= input_length {
                if convert_flags & PARTIAL_INPUT != 0 {
                    return Ok(ConvertResult::SourceBufferEmpty);
                }
                if flags & INVALID_REPLACE != 0 {
                    replace()?;
                    continue;
                }
                return Ok(ConvertResult::IncompleteInput);
            }
            if flags & INVALID_REPLACE != 0 {
                replace()?;
                continue;
            }
            // A lead byte that expected more bytes stopped at a byte that
            // does not continue it. Ruby reports that byte to read again.
            let unit = super::nat_rust_encoding_property(source, super::EncodingProperty::CodeUnitSize);
            if expected > unit && decoded.length < expected && position.wrapping_add(unit) <= input_length {
                state.readagain_start = *position;
                state.readagain_length = unit;
                *position = position.wrapping_add(unit);
            }
            return Ok(ConvertResult::InvalidByteSequence);
        }

        let mut unicode = super::to_unicode(source, decoded.codepoint);
        if is_marker(unicode) {
            state.marker = unicode;
            return Ok(ConvertResult::Unimplemented);
        }
        if unicode < 0 {
            if flags & UNDEF_REPLACE != 0 {
                replace()?;
                continue;
            }
            record(state, DECODE_ERROR, start, decoded.length);
            state.error_codepoint = decoded.codepoint;
            return Ok(ConvertResult::UndefinedConversion);
        }

        if unicode == '\n' as i64 {
            if flags & CRLF_NEWLINE != 0 {
                let carriage_return = super::from_unicode(destination, '\r' as i64);
                let mut bytes = [0u8; 4];
                let size = super::encode(destination, carriage_return, &mut bytes);
                append(output, bytes.as_ptr(), size)?;
            } else if flags & CR_NEWLINE != 0 {
                unicode = '\r' as i64;
            }
        } else if unicode == '\r' as i64 {
            if flags & UNIVERSAL_NEWLINE != 0 {
                if *position < input_length {
                    let mut peek = *position;
                    let next = super::next_codepoint(source, input, input_length, &mut peek);
                    if next.valid && next.codepoint == '\n' as i64 {
                        *position = peek;
                    }
                }
                unicode = '\n' as i64;
            } else if flags & LF_NEWLINE != 0 {
                unicode = '\n' as i64;
            }
        }

        if flags & (XML_TEXT | XML_ATTR_CONTENT) != 0 {
            let entity: Option<&[u8]> = match unicode {
                0x26 => Some(b"&amp;"),
                0x3C => Some(b"&lt;"),
                0x3E => Some(b"&gt;"),
                0x22 if flags & XML_ATTR_CONTENT != 0 => Some(b"&quot;"),
                _ => None,
            };
            if let Some(entity) = entity {
                append_text(output, entity)?;
                continue;
            }
        }

        let target = super::from_unicode(destination, unicode);
        if is_marker(target) {
            state.marker = target;
            return Ok(ConvertResult::Unimplemented);
        }
        if target < 0 {
            if flags & UNDEF_REPLACE != 0 {
                replace()?;
                continue;
            }
            if flags & (XML_TEXT | XML_ATTR_CONTENT) != 0 {
                append_numeric_entity(output, unicode)?;
                continue;
            }
            record(state, ENCODE_ERROR, start, decoded.length);
            state.error_codepoint = unicode;
            return Ok(ConvertResult::UndefinedConversion);
        }

        let mut bytes = [0u8; 4];
        let size = super::encode(destination, target, &mut bytes);
        if size == 0 {
            state.marker = 0;
            return Ok(ConvertResult::Unimplemented);
        }
        let produced = unsafe { (*output).len() }.wrapping_add(size);
        if request.max_output >= 0 && produced as isize > request.max_output {
            state.pending = bytes;
            state.pending_length = size;
            return Ok(ConvertResult::DestinationBufferFull);
        }
        append(output, bytes.as_ptr(), size)?;
        if convert_flags & AFTER_OUTPUT != 0 {
            return Ok(ConvertResult::AfterOutput);
        }
    }

    Ok(if convert_flags & PARTIAL_INPUT != 0 { ConvertResult::SourceBufferEmpty } else { ConvertResult::Finished })
}

/// # Safety
///
/// See `convert`.
pub(super) unsafe fn transcode(request: &ConvertRequest, position: &mut usize, state: &mut ConvertState) -> ByteResult<ConvertResult> {
    *state = ConvertState {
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
    unsafe { convert(request, position, state) }
}

pub(super) enum DirectOutcome {
    Converted,
    InvalidByteSequence,
    UndefinedConversion,
    Unimplemented,
}

/// Convert every character without decorators or replacement, as used for
/// replacement and inserted strings. On `Unimplemented`, `marker` holds the
/// encoding's marker.
///
/// # Safety
///
/// The input holds `length` readable bytes.
pub(super) unsafe fn transcode_directly(
    source: usize,
    destination: usize,
    input: *const u8,
    length: usize,
    output: *mut Bytes,
    marker: &mut i64,
) -> ByteResult<DirectOutcome> {
    let input = unsafe { super::raw_slice(input, length) };
    let mut position = 0;
    while position < length {
        let decoded = super::next_codepoint(source, input, length, &mut position);
        if decoded.length == 0 {
            break;
        }
        if !decoded.valid || decoded.codepoint < 0 {
            return Ok(DirectOutcome::InvalidByteSequence);
        }
        let unicode = super::to_unicode(source, decoded.codepoint);
        let target = if unicode < 0 { unicode } else { super::from_unicode(destination, unicode) };
        if is_marker(target) {
            *marker = target;
            return Ok(DirectOutcome::Unimplemented);
        }
        if target < 0 {
            return Ok(DirectOutcome::UndefinedConversion);
        }
        let mut bytes = [0u8; 4];
        let size = super::encode(destination, target, &mut bytes);
        if size == 0 {
            *marker = 0;
            return Ok(DirectOutcome::Unimplemented);
        }
        append(output, bytes.as_ptr(), size)?;
    }
    Ok(DirectOutcome::Converted)
}
