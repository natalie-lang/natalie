// Character decoding for the encodings Natalie implements natively.
//
// Each operation reads from a byte buffer and a starting index supplied by
// the native string. Lengths and indices are in bytes.

mod cjk_tables;
pub(crate) mod converter;
mod multibyte;
mod single_byte;
mod transcode;

use core::ffi::CStr;

/// # Safety
///
/// The index must be less than the buffer length.
unsafe fn byte(bytes: *const u8, index: usize) -> u8 {
    unsafe { bytes.wrapping_add(index).read() }
}

pub(crate) struct Decoded {
    pub(crate) valid: bool,
    pub(crate) length: usize,
    pub(crate) codepoint: i64,
}

/// Decode the UTF-8 character at `index`, advancing past the bytes it uses.
/// An invalid lead byte or continuation consumes the bytes read so far.
///
/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn utf8_next_codepoint(bytes: *const u8, length: usize, index: &mut usize) -> Decoded {
    if *index >= length {
        return Decoded { valid: true, length: 0, codepoint: -1 };
    }
    let start = *index;
    let lead = unsafe { byte(bytes, start) };
    let (mut codepoint, mut count): (i64, usize) = if lead >> 3 == 0b11110 {
        (((lead ^ 0xF0) as i64) << 18, 4)
    } else if lead >> 4 == 0b1110 {
        (((lead ^ 0xE0) as i64) << 12, 3)
    } else if lead >> 5 == 0b110 {
        (((lead ^ 0xC0) as i64) << 6, 2)
    } else if lead >> 7 == 0 {
        (lead as i64, 1)
    } else {
        *index = start.wrapping_add(1);
        return Decoded { valid: false, length: 1, codepoint: lead as i64 };
    };

    // Continuation bytes fill six bits each, from the most significant end.
    let mut position: usize = 1;
    while position < count {
        let offset = start.wrapping_add(position);
        if offset >= length {
            break;
        }
        let value = unsafe { byte(bytes, offset) };
        if value >> 6 != 0b10 {
            *index = start.wrapping_add(position);
            return Decoded { valid: false, length: position, codepoint };
        }
        let bits = (value ^ 0x80) as i64;
        codepoint |= match count.wrapping_sub(position) {
            3 => bits << 12,
            2 => bits << 6,
            _ => bits,
        };
        position = position.wrapping_add(1);
    }

    if start.wrapping_add(count) > length {
        let remaining = length.wrapping_sub(start);
        *index = length;
        return Decoded { valid: false, length: remaining, codepoint };
    }

    let mut valid = true;
    match count {
        2 => {
            // U+0080..U+07FF needs one of the lead byte's upper four bits.
            if unsafe { byte(bytes, start) } & 0b11110 == 0 {
                valid = false;
                count = 1;
            }
        }
        3 => {
            // U+0800..U+FFFF, excluding the surrogates U+D800..U+DFFF.
            let first = unsafe { byte(bytes, start) } & 0b1111;
            let second = unsafe { byte(bytes, start.wrapping_add(1)) } & 0b111111;
            if (first == 0 && second & 0b100000 == 0) || (first == 0b1101 && second >> 5 == 1) {
                valid = false;
                count = 1;
            }
        }
        4 => {
            // U+10000..U+10FFFF
            let value = ((unsafe { byte(bytes, start) } & 0b111) as u32) << 18
                | ((unsafe { byte(bytes, start.wrapping_add(1)) } & 0b111111) as u32) << 12
                | ((unsafe { byte(bytes, start.wrapping_add(2)) } & 0b111111) as u32) << 6
                | (unsafe { byte(bytes, start.wrapping_add(3)) } & 0b111111) as u32;
            if value < 0x10000 || value > 0x10FFFF {
                valid = false;
                count = 1;
            }
        }
        _ => {}
    }
    *index = start.wrapping_add(count);
    Decoded { valid, length: count, codepoint }
}

/// Decode the character at `index` for character iteration. An invalid
/// sequence yields a single byte.
///
/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn utf8_next_char(bytes: *const u8, length: usize, index: &mut usize) -> (bool, usize) {
    let start = *index;
    let decoded = unsafe { utf8_next_codepoint(bytes, length, index) };
    if !decoded.valid && decoded.length > 1 {
        *index = start.wrapping_add(1);
        return (false, 1);
    }
    (decoded.valid, decoded.length)
}

/// Step back over the character that ends at `index`. Returns the validity
/// and character length, leaving `index` at its first byte. A zero length
/// means there is no character.
///
/// # Safety
///
/// The buffer holds at least `index` readable bytes.
pub(crate) unsafe fn utf8_prev_char(bytes: *const u8, index: &mut usize) -> (bool, usize) {
    if *index == 0 {
        return (true, 0);
    }
    let mut count: usize = 1;
    *index = index.wrapping_sub(1);
    let mut current = unsafe { byte(bytes, *index) };
    if current <= 127 {
        return (true, 1);
    }
    while current >> 6 != 0b11 {
        if *index == 0 {
            return (false, 0);
        }
        *index = index.wrapping_sub(1);
        count = count.wrapping_add(1);
        if count > 4 {
            *index = index.wrapping_add(4);
            return (false, 1);
        }
        current = unsafe { byte(bytes, *index) };
    }
    (true, count)
}

/// Return the byte length of the grapheme cluster at `index` and advance
/// past it. Variation selectors and zero-width joiners extend the cluster.
///
/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn utf8_next_grapheme_cluster(bytes: *const u8, length: usize, index: &mut usize) -> usize {
    let (_, mut size) = unsafe { utf8_next_char(bytes, length, index) };
    let mut join_next = false;
    let mut lookahead = *index;
    loop {
        let next = unsafe { utf8_next_codepoint(bytes, length, &mut lookahead) };
        if !next.valid || next.length == 0 {
            break;
        }
        let selector = next.codepoint >= 0xFE00 && next.codepoint <= 0xFE0F;
        let joiner = next.codepoint == 0x200D;
        if !selector && !joiner {
            break;
        }
        size = size.wrapping_add(next.length);
        *index = lookahead;
        join_next |= joiner;
    }
    if join_next {
        lookahead = *index;
        let next = unsafe { utf8_next_codepoint(bytes, length, &mut lookahead) };
        if next.valid && next.codepoint != 0 {
            size = size.wrapping_add(next.length);
            *index = lookahead;
        }
    }
    size
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn utf8_decode(bytes: *const u8, length: usize) -> i64 {
    let at = |index| (unsafe { byte(bytes, index) }) as i64;
    match length {
        1 => at(0),
        2 => ((at(0) ^ 0xC0) << 6).wrapping_add(at(1) ^ 0x80),
        3 => ((at(0) ^ 0xE0) << 12).wrapping_add((at(1) ^ 0x80) << 6).wrapping_add(at(2) ^ 0x80),
        4 => ((at(0) ^ 0xF0) << 18)
            .wrapping_add((at(1) ^ 0x80) << 12)
            .wrapping_add((at(2) ^ 0x80) << 6)
            .wrapping_add(at(3) ^ 0x80),
        _ => -1,
    }
}

/// # Safety
///
/// Two bytes at `offset` are readable.
unsafe fn utf16_unit(bytes: *const u8, offset: usize, big_endian: bool) -> u32 {
    let first = unsafe { byte(bytes, offset) } as u32;
    let second = unsafe { byte(bytes, offset.wrapping_add(1)) } as u32;
    if big_endian { first << 8 | second } else { second << 8 | first }
}

fn is_high_surrogate(unit: u32) -> bool {
    unit >= 0xD800 && unit <= 0xDBFF
}

fn is_low_surrogate(unit: u32) -> bool {
    unit >= 0xDC00 && unit <= 0xDFFF
}

fn is_surrogate(unit: u32) -> bool {
    unit >= 0xD800 && unit <= 0xDFFF
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn utf16_next_char(bytes: *const u8, length: usize, index: &mut usize, big_endian: bool) -> (bool, usize) {
    let start = *index;
    if start >= length {
        return (true, 0);
    }
    if start.wrapping_add(1) >= length {
        *index = start.wrapping_add(1);
        return (false, 1);
    }
    let first = unsafe { utf16_unit(bytes, start, big_endian) };
    *index = start.wrapping_add(2);
    if !is_surrogate(first) {
        return (true, 2);
    }
    if start.wrapping_add(3) >= length {
        return (false, 2);
    }
    let second = unsafe { utf16_unit(bytes, start.wrapping_add(2), big_endian) };
    if is_high_surrogate(first) && is_low_surrogate(second) {
        *index = start.wrapping_add(4);
        return (true, 4);
    }
    (false, 2)
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes.
unsafe fn utf16_prev_char(bytes: *const u8, index: &mut usize, big_endian: bool) -> (bool, usize) {
    let end = *index;
    if end == 0 {
        return (true, 0);
    }
    if end % 2 == 1 {
        *index = end.wrapping_sub(1);
        return (false, 1);
    }
    let last = unsafe { utf16_unit(bytes, end.wrapping_sub(2), big_endian) };
    if !is_surrogate(last) {
        *index = end.wrapping_sub(2);
        return (true, 2);
    }
    if end < 4 {
        *index = end.wrapping_sub(2);
        return (false, 2);
    }
    let first = unsafe { utf16_unit(bytes, end.wrapping_sub(4), big_endian) };
    if is_high_surrogate(first) && is_low_surrogate(last) {
        *index = end.wrapping_sub(4);
        return (true, 4);
    }
    *index = end.wrapping_sub(2);
    (false, 2)
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn utf16_decode(bytes: *const u8, length: usize, big_endian: bool) -> i64 {
    match length {
        2 => (unsafe { utf16_unit(bytes, 0, big_endian) }) as i64,
        4 => {
            let high = unsafe { utf16_unit(bytes, 0, big_endian) } as i64;
            let low = unsafe { utf16_unit(bytes, 2, big_endian) } as i64;
            (high.wrapping_sub(0xD800) << 10).wrapping_add(low.wrapping_sub(0xDC00)).wrapping_add(0x10000)
        }
        _ => -1,
    }
}

/// # Safety
///
/// Four bytes are readable.
unsafe fn utf32_decode(bytes: *const u8, big_endian: bool) -> i64 {
    let at = |offset| (unsafe { byte(bytes, offset) }) as u32;
    let value = if big_endian {
        at(0) << 24 | at(1) << 16 | at(2) << 8 | at(3)
    } else {
        at(3) << 24 | at(2) << 16 | at(1) << 8 | at(0)
    };
    // A value above i32::MAX reads as negative, which marks it invalid.
    value as i32 as i64
}

fn valid_unicode(codepoint: i64) -> bool {
    codepoint >= 0 && codepoint <= 0x10FFFF && !(codepoint >= 0xD800 && codepoint <= 0xDFFF)
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn utf32_next_char(bytes: *const u8, length: usize, index: &mut usize, big_endian: bool) -> (bool, usize) {
    let start = *index;
    if start >= length {
        return (true, 0);
    }
    if start.wrapping_add(4) > length {
        *index = length;
        return (false, length.wrapping_sub(start));
    }
    *index = start.wrapping_add(4);
    (valid_unicode(unsafe { utf32_decode(bytes.wrapping_add(start), big_endian) }), 4)
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes.
unsafe fn utf32_prev_char(bytes: *const u8, index: &mut usize, big_endian: bool) -> (bool, usize) {
    let end = *index;
    if end == 0 {
        return (true, 0);
    }
    if end < 4 {
        *index = 0;
        return (false, end);
    }
    *index = end.wrapping_sub(4);
    (valid_unicode(unsafe { utf32_decode(bytes.wrapping_add(*index), big_endian) }), 4)
}

/// Write a codepoint as UTF-16 or UTF-32 and return the byte count. Zero
/// means UTF-16 cannot represent the codepoint.
///
/// # Safety
///
/// The output has room for four bytes.
unsafe fn wide_encode(codepoint: i64, unit: u8, big_endian: bool, output: *mut u8) -> usize {
    let write_unit = |offset: usize, value: i64, width: usize| {
        let mut position = 0;
        while position < width {
            let shift = if big_endian { width.wrapping_sub(1).wrapping_sub(position) } else { position };
            let part = match shift {
                0 => value,
                1 => value >> 8,
                2 => value >> 16,
                _ => value >> 24,
            };
            unsafe { output.wrapping_add(offset.wrapping_add(position)).write(part as u8) };
            position = position.wrapping_add(1);
        }
    };
    if unit == 4 {
        // The high byte is always zero for codepoints Ruby can encode.
        write_unit(0, codepoint & 0xFF_FFFF, 4);
        return 4;
    }
    if codepoint <= 0xFFFF {
        write_unit(0, codepoint, 2);
        return 2;
    }
    if codepoint > 0x10FFFF {
        return 0;
    }
    let offset = codepoint.wrapping_sub(0x10000);
    write_unit(0, (offset >> 10).wrapping_add(0xD800), 2);
    write_unit(2, (offset & 0x3FF).wrapping_add(0xDC00), 2);
    4
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn wide_expected_byte_count(
    bytes: *const u8, length: usize, index: usize, unit: u8, big_endian: bool,
) -> i32 {
    if unit == 4 {
        return 4;
    }
    if index.wrapping_add(1) >= length {
        return 2;
    }
    if is_high_surrogate(unsafe { utf16_unit(bytes, index, big_endian) }) { 4 } else { 2 }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn wide_is_char_boundary(
    bytes: *const u8, length: usize, offset: usize, unit: u8, big_endian: bool,
) -> bool {
    if unit == 4 {
        return offset % 4 == 0;
    }
    if offset == 0 || offset >= length {
        return true;
    }
    if offset % 2 != 0 || offset.wrapping_add(2) > length {
        return false;
    }
    !is_low_surrogate(unsafe { utf16_unit(bytes, offset, big_endian) })
}

// Every native encoding belongs to one decoding family. Keep these numbers
// in sync with Encoding in encodings.hpp.
#[derive(Clone, Copy)]
enum Family {
    Utf8,
    Wide { unit: u8, big_endian: bool },
    SingleByte,
    MultiByte,
    // UTF-16 and UTF-32 with a byte order mark. Only codepoint decoding
    // looks at the mark; otherwise they behave like other dummy encodings.
    Marked { unit: u8 },
    Dummy,
}

const IBM037: usize = 10;

fn family(encoding: usize) -> Family {
    match encoding {
        3 => Family::Utf8,
        4 => Family::Wide { unit: 4, big_endian: false },
        5 => Family::Wide { unit: 4, big_endian: true },
        6 => Family::Wide { unit: 2, big_endian: false },
        7 => Family::Wide { unit: 2, big_endian: true },
        8 | 9 | 57 => Family::MultiByte,
        1 | 2 | 10..=52 => Family::SingleByte,
        53 => Family::Marked { unit: 2 },
        54 => Family::Marked { unit: 4 },
        _ => Family::Dummy,
    }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn next_char(encoding: usize, bytes: *const u8, length: usize, index: &mut usize) -> (bool, usize) {
    let mut size = 0;
    let valid = match family(encoding) {
        Family::Utf8 => return unsafe { utf8_next_char(bytes, length, index) },
        Family::Wide { unit: 4, big_endian } => return unsafe { utf32_next_char(bytes, length, index, big_endian) },
        Family::Wide { big_endian, .. } => return unsafe { utf16_next_char(bytes, length, index, big_endian) },
        Family::SingleByte => unsafe { single_byte::next_char(encoding, bytes, length, index, &mut size) },
        Family::MultiByte => {
            let (valid, count) = unsafe { multibyte::next_char(encoding, bytes, length, index) };
            size = count;
            valid
        },
        Family::Marked { .. } | Family::Dummy => {
            if *index >= length {
                return (true, 0);
            }
            *index = index.wrapping_add(1);
            return (true, 1);
        }
    };
    (valid, size)
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes.
pub(crate) unsafe fn prev_char(encoding: usize, bytes: *const u8, index: &mut usize) -> (bool, usize) {
    let mut size = 0;
    let valid = match family(encoding) {
        Family::Utf8 => return unsafe { utf8_prev_char(bytes, index) },
        Family::Wide { unit: 4, big_endian } => return unsafe { utf32_prev_char(bytes, index, big_endian) },
        Family::Wide { big_endian, .. } => return unsafe { utf16_prev_char(bytes, index, big_endian) },
        Family::SingleByte => unsafe { single_byte::prev_char(encoding, bytes, index, &mut size) },
        Family::MultiByte => {
            let (valid, count) = unsafe { multibyte::prev_char(encoding, bytes, index) };
            size = count;
            valid
        },
        Family::Marked { .. } | Family::Dummy => {
            if *index == 0 {
                return (true, 0);
            }
            *index = index.wrapping_sub(1);
            return (true, 1);
        }
    };
    (valid, size)
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn decode(encoding: usize, bytes: *const u8, length: usize) -> i64 {
    if length == 0 {
        return -1;
    }
    match family(encoding) {
        Family::Utf8 => unsafe { utf8_decode(bytes, length) },
        Family::Wide { unit: 4, big_endian } => {
            if length == 4 { unsafe { utf32_decode(bytes, big_endian) } } else { -1 }
        }
        Family::Wide { big_endian, .. } => unsafe { utf16_decode(bytes, length, big_endian) },
        Family::SingleByte => unsafe { single_byte::decode(encoding, bytes, length) },
        Family::MultiByte => unsafe { multibyte::decode(encoding, bytes, length) },
        Family::Marked { .. } | Family::Dummy => if length == 1 { (unsafe { byte(bytes, 0) }) as i64 } else { -1 },
    }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
pub(crate) unsafe fn next_codepoint(encoding: usize, bytes: *const u8, length: usize, index: &mut usize) -> Decoded {
    match family(encoding) {
        Family::Utf8 => return unsafe { utf8_next_codepoint(bytes, length, index) },
        Family::Marked { unit } if *index < length && length >= unit as usize => {
            let at = |offset| unsafe { byte(bytes, offset) };
            let marked = if unit == 2 {
                match (at(0), at(1)) {
                    (0xFE, 0xFF) => Some(7),
                    (0xFF, 0xFE) => Some(6),
                    _ => None,
                }
            } else {
                match (at(0), at(1), at(2), at(3)) {
                    (0x00, 0x00, 0xFE, 0xFF) => Some(5),
                    (0xFF, 0xFE, 0x00, 0x00) => Some(4),
                    _ => None,
                }
            };
            if let Some(delegate) = marked {
                if *index == 0 {
                    *index = unit as usize;
                }
                return unsafe { next_codepoint(delegate, bytes, length, index) };
            }
        }
        _ => {}
    }
    let start = *index;
    let (valid, size) = unsafe { next_char(encoding, bytes, length, index) };
    let codepoint = if size == 0 { 0 } else { unsafe { decode(encoding, bytes.wrapping_add(start), size) } };
    Decoded { valid, length: size, codepoint }
}

/// # Safety
///
/// The output has room for four bytes.
pub(crate) unsafe fn encode(encoding: usize, codepoint: i64, output: *mut u8) -> usize {
    match family(encoding) {
        Family::Utf8 if codepoint < 0 => {}
        Family::Utf8 if codepoint >= 0x200000 => {
            unsafe {
                output.write(0xFF);
                output.wrapping_add(1).write(0xFD);
            }
            return 2;
        }
        Family::Utf8 => return unsafe { crate::string_object::nat_rust_write_utf8_codepoint(codepoint as u32, output) },
        Family::Wide { unit, big_endian } => return unsafe { wide_encode(codepoint, unit, big_endian, output) },
        Family::MultiByte => return unsafe { multibyte::encode(encoding, codepoint, output) },
        _ => {}
    }
    unsafe { output.write(codepoint as u8) };
    1
}

fn valid_codepoint(encoding: usize, codepoint: i64) -> bool {
    match family(encoding) {
        Family::Utf8 | Family::Wide { .. } => valid_unicode(codepoint),
        Family::SingleByte => single_byte::valid_codepoint(encoding, codepoint),
        Family::MultiByte => multibyte::valid_codepoint(encoding, codepoint),
        Family::Marked { .. } | Family::Dummy => codepoint >= 0 && codepoint <= 0xFF,
    }
}

fn in_codepoint_range(encoding: usize, codepoint: i64) -> bool {
    match family(encoding) {
        Family::Utf8 => codepoint >= 0 && codepoint < 0x110000,
        Family::Wide { .. } => codepoint >= 0 && codepoint < 0x10000000000,
        Family::MultiByte => multibyte::in_range(encoding, codepoint),
        _ => valid_codepoint(encoding, codepoint),
    }
}

fn to_unicode(encoding: usize, codepoint: i64) -> i64 {
    match family(encoding) {
        Family::SingleByte => single_byte::to_unicode(encoding, codepoint),
        Family::MultiByte => multibyte::to_unicode(encoding, codepoint),
        _ => codepoint,
    }
}

fn from_unicode(encoding: usize, codepoint: i64) -> i64 {
    match family(encoding) {
        Family::SingleByte => single_byte::from_unicode(encoding, codepoint),
        Family::MultiByte => multibyte::from_unicode(encoding, codepoint),
        Family::Marked { .. } | Family::Dummy => -1,
        _ => codepoint,
    }
}

pub(crate) fn is_ascii_compatible(encoding: usize) -> bool {
    match family(encoding) {
        Family::Utf8 | Family::MultiByte => true,
        Family::SingleByte => encoding != IBM037,
        _ => false,
    }
}

pub(crate) fn is_dummy(encoding: usize) -> bool {
    matches!(family(encoding), Family::Marked { .. } | Family::Dummy) || encoding == IBM037
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn is_char_boundary(encoding: usize, bytes: *const u8, length: usize, offset: usize) -> bool {
    match family(encoding) {
        Family::Wide { unit, big_endian } => {
            return unsafe { wide_is_char_boundary(bytes, length, offset, unit, big_endian) };
        }
        Family::SingleByte => return true,
        _ => {}
    }
    if offset == 0 || offset >= length {
        return true;
    }
    if matches!(family(encoding), Family::Utf8) {
        return unsafe { byte(bytes, offset) } & 0xC0 != 0x80;
    }
    // Walk back to an ASCII byte, which always starts a character in an
    // ASCII-compatible encoding, then decode forward (as Onigmo does).
    let mut index = 0;
    if is_ascii_compatible(encoding) {
        let mut position = offset;
        while position > 0 {
            if unsafe { byte(bytes, position.wrapping_sub(1)) } < 0x80 {
                index = position;
                break;
            }
            position = position.wrapping_sub(1);
        }
    }
    while index < offset {
        if unsafe { next_char(encoding, bytes, length, &mut index) }.1 == 0 {
            return false;
        }
    }
    index == offset
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn valid_string(encoding: usize, bytes: *const u8, length: usize) -> bool {
    match family(encoding) {
        Family::SingleByte => return unsafe { single_byte::valid_string(encoding, bytes, length) },
        Family::Marked { .. } | Family::Dummy => return true,
        _ => {}
    }
    let mut index = 0;
    loop {
        let decoded = unsafe { next_codepoint(encoding, bytes, length, &mut index) };
        if !decoded.valid {
            return false;
        }
        if decoded.length == 0 {
            return true;
        }
    }
}

/// # Safety
///
/// The index must be within the buffer.
unsafe fn expected_byte_count(encoding: usize, bytes: *const u8, length: usize, index: usize) -> i32 {
    match family(encoding) {
        Family::Utf8 => {
            let first = unsafe { byte(bytes, index) };
            if first >> 3 == 0b11110 {
                4
            } else if first >> 4 == 0b1110 {
                3
            } else if first >> 5 == 0b110 {
                2
            } else {
                1
            }
        }
        Family::Wide { unit, big_endian } => unsafe {
            wide_expected_byte_count(bytes, length, index, unit, big_endian)
        },
        Family::MultiByte => unsafe { multibyte::expected_byte_count(encoding, bytes, index) },
        _ => 1,
    }
}

// Keep these property tags in sync with encoding_object.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native bridge selects the property.
pub(crate) enum EncodingProperty {
    AsciiCompatible,
    Dummy,
    SingleByte,
    CodeUnitSize,
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_property(encoding: usize, property: EncodingProperty) -> usize {
    match property {
        EncodingProperty::AsciiCompatible => is_ascii_compatible(encoding) as usize,
        EncodingProperty::Dummy => is_dummy(encoding) as usize,
        EncodingProperty::SingleByte => matches!(family(encoding), Family::SingleByte) as usize,
        EncodingProperty::CodeUnitSize => match family(encoding) {
            Family::Wide { unit, .. } => unit as usize,
            _ => 1,
        },
    }
}

// Keep these codepoint operation tags in sync with encoding_object.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native bridge selects the operation.
pub(crate) enum CodepointOperation {
    Valid,
    InRange,
    ToUnicode,
    FromUnicode,
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_codepoint(encoding: usize, operation: CodepointOperation, codepoint: i64) -> i64 {
    match operation {
        CodepointOperation::Valid => valid_codepoint(encoding, codepoint) as i64,
        CodepointOperation::InRange => in_codepoint_range(encoding, codepoint) as i64,
        CodepointOperation::ToUnicode => to_unicode(encoding, codepoint),
        CodepointOperation::FromUnicode => from_unicode(encoding, codepoint),
    }
}

/// # Safety
///
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_next_char(
    encoding: usize, bytes: *const u8, length: usize, index: *mut usize, size: *mut usize,
) -> bool {
    let (valid, count) = unsafe { next_char(encoding, bytes, length, &mut *index) };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_prev_char(
    encoding: usize, bytes: *const u8, index: *mut usize, size: *mut usize,
) -> bool {
    let (valid, count) = unsafe { prev_char(encoding, bytes, &mut *index) };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_next_codepoint(
    encoding: usize, bytes: *const u8, length: usize, index: *mut usize, size: *mut i32, codepoint: *mut i64,
) -> bool {
    let decoded = unsafe { next_codepoint(encoding, bytes, length, &mut *index) };
    unsafe {
        size.write(decoded.length as i32);
        codepoint.write(decoded.codepoint);
    }
    decoded.valid
}

/// # Safety
///
/// The buffer holds `length` readable bytes and the index is writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_next_grapheme_cluster(
    encoding: usize, bytes: *const u8, length: usize, index: *mut usize,
) -> usize {
    let index = unsafe { &mut *index };
    if matches!(family(encoding), Family::Utf8) {
        return unsafe { utf8_next_grapheme_cluster(bytes, length, index) };
    }
    unsafe { next_char(encoding, bytes, length, index) }.1
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_decode(encoding: usize, bytes: *const u8, length: usize) -> i64 {
    unsafe { decode(encoding, bytes, length) }
}

/// # Safety
///
/// The output has room for four bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_encode(encoding: usize, codepoint: i64, output: *mut u8) -> usize {
    unsafe { encode(encoding, codepoint, output) }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_is_char_boundary(
    encoding: usize, bytes: *const u8, length: usize, offset: usize,
) -> bool {
    unsafe { is_char_boundary(encoding, bytes, length, offset) }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_valid_string(encoding: usize, bytes: *const u8, length: usize) -> bool {
    unsafe { valid_string(encoding, bytes, length) }
}

/// # Safety
///
/// The index must be within the buffer.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_expected_byte_count(
    encoding: usize, bytes: *const u8, length: usize, index: usize,
) -> i32 {
    unsafe { expected_byte_count(encoding, bytes, length, index) }
}

extern "C" {
}

struct StringBytes {
    bytes: *const u8,
    length: usize,
    encoding: usize,
}

/// # Safety
///
/// The string is live and is not mutated while the bytes are in use.
unsafe fn string_bytes(string: *mut core::ffi::c_void) -> StringBytes {
    unsafe {
        StringBytes {
            bytes: crate::string_object::string_bytes_address(string),
            length: crate::string_object::string_length_at(string),
            encoding: crate::string_object::encoding_number(crate::string_object::string_encoding(string)),
        }
    }
}

/// # Safety
///
/// The string is live.
pub(crate) unsafe fn string_single_byte_encoding(string: *mut core::ffi::c_void) -> bool {
    matches!(family(unsafe { string_bytes(string) }.encoding), Family::SingleByte)
}

/// Advance past the character at `offset`. Returns false at the end.
///
/// # Safety
///
/// The string is live.
pub(crate) unsafe fn string_next_character(string: *mut core::ffi::c_void, offset: &mut usize) -> bool {
    let text = unsafe { string_bytes(string) };
    unsafe { next_char(text.encoding, text.bytes, text.length, offset) }.1 != 0
}

/// # Safety
///
/// The string is live.
pub(crate) unsafe fn string_char_boundary(string: *mut core::ffi::c_void, offset: usize) -> bool {
    let text = unsafe { string_bytes(string) };
    unsafe { is_char_boundary(text.encoding, text.bytes, text.length, offset) }
}

/// Step back over the character before `offset` and return its codepoint,
/// or -1 when there is none.
///
/// # Safety
///
/// The string is live and `offset` is within it.
pub(crate) unsafe fn previous_string_codepoint(string: *mut core::ffi::c_void, offset: &mut usize) -> i64 {
    let text = unsafe { string_bytes(string) };
    let (_, size) = unsafe { prev_char(text.encoding, text.bytes, offset) };
    if size == 0 {
        return -1;
    }
    unsafe { decode(text.encoding, text.bytes.wrapping_add(*offset), size) }
}

/// Advance past the character at `offset` and return its codepoint, or -1
/// at the end or for an invalid character.
///
/// # Safety
///
/// The string is live.
pub(crate) unsafe fn quote_character(string: *mut core::ffi::c_void, offset: &mut usize) -> i64 {
    let text = unsafe { string_bytes(string) };
    let start = *offset;
    let (valid, size) = unsafe { next_char(text.encoding, text.bytes, text.length, offset) };
    if size == 0 || !valid {
        return -1;
    }
    unsafe { decode(text.encoding, text.bytes.wrapping_add(start), size) }
}

extern "C" {
}

const US_ASCII: usize = 2;
pub(crate) const UTF_8: usize = 3;
pub(crate) const UTF_32LE: usize = 4;
pub(crate) const UTF_32BE: usize = 5;
pub(crate) const UTF_16LE: usize = 6;
pub(crate) const UTF_16BE: usize = 7;

fn encoding_number(encoding: *mut core::ffi::c_void) -> usize {
    unsafe { crate::string_object::encoding_number(encoding) }
}

/// The encoding that can hold text in both encodings, or null.
pub(crate) fn compatible_encodings(
    first: *mut core::ffi::c_void, first_ascii: bool, second: *mut core::ffi::c_void, second_ascii: bool,
) -> *mut core::ffi::c_void {
    if first == second {
        return first;
    }
    if !is_ascii_compatible(encoding_number(first)) || !is_ascii_compatible(encoding_number(second)) {
        return core::ptr::null_mut();
    }
    match (first_ascii, second_ascii) {
        (true, true) | (false, true) => first,
        (true, false) => second,
        (false, false) => core::ptr::null_mut(),
    }
}

/// # Safety
///
/// Both strings are live.
pub(crate) unsafe fn compatible_string_encodings(
    first: *mut core::ffi::c_void, second: *mut core::ffi::c_void,
) -> *mut core::ffi::c_void {
    use crate::string_object::nat_rust_string_ascii_only as ascii_only;
    let (first_encoding, second_encoding) = unsafe { (crate::string_object::string_encoding(first), crate::string_object::string_encoding(second)) };
    if first_encoding == second_encoding || unsafe { crate::string_object::string_length_at(second) } == 0 {
        return first_encoding;
    }
    if unsafe { crate::string_object::string_length_at(first) } == 0 {
        return if is_ascii_compatible(encoding_number(first_encoding)) && unsafe { ascii_only(second) } {
            first_encoding
        } else {
            second_encoding
        };
    }
    compatible_encodings(first_encoding, unsafe { ascii_only(first) }, second_encoding, unsafe { ascii_only(second) })
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_compatible_encodings(
    first: *mut core::ffi::c_void, first_ascii: bool, second: *mut core::ffi::c_void, second_ascii: bool,
) -> *mut core::ffi::c_void {
    compatible_encodings(first, first_ascii, second, second_ascii)
}

/// # Safety
///
/// Both strings are live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_compatible_string_encodings(
    first: *mut core::ffi::c_void, second: *mut core::ffi::c_void,
) -> *mut core::ffi::c_void {
    unsafe { compatible_string_encodings(first, second) }
}

/// Encoding.compatible? for Strings, Symbols, Regexps, and Encodings.
///
/// # Safety
///
/// The environment and values are live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_compatible_value_encodings(
    env: *mut core::ffi::c_void, first: crate::Value, second: crate::Value,
) -> crate::Value {
    use crate::object::{nat_rust_value_type, STRING, SYMBOL};
    use crate::Value;
    let pointer = |value: Value| value.to_bits() as *mut core::ffi::c_void;
    let as_value = |encoding: *mut core::ffi::c_void| {
        if encoding.is_null() { Value::NIL } else { Value::from_bits(encoding as u64) }
    };
    let (first_encoding, second_encoding) = (nat_rust_value_encoding(env, first), nat_rust_value_encoding(env, second));
    if first_encoding.is_null() || second_encoding.is_null() {
        return Value::NIL;
    }
    if first_encoding == second_encoding {
        return as_value(first_encoding);
    }
    let first_string = unsafe { nat_rust_value_type(first) } == STRING;
    let second_string = unsafe { nat_rust_value_type(second) } == STRING;
    if first_string && second_string {
        return as_value(unsafe { compatible_string_encodings(pointer(first), pointer(second)) });
    }
    if second_string && unsafe { crate::string_object::string_length_at(pointer(second)) } == 0 {
        return as_value(first_encoding);
    }
    if !is_ascii_compatible(encoding_number(first_encoding)) || !is_ascii_compatible(encoding_number(second_encoding)) {
        return Value::NIL;
    }
    if !second_string && encoding_number(second_encoding) == US_ASCII {
        return as_value(first_encoding);
    }
    if !first_string && encoding_number(first_encoding) == US_ASCII {
        return as_value(second_encoding);
    }
    if !first_string && !second_string {
        // A Symbol is ASCII-only exactly when its encoding is US-ASCII.
        let ascii = |value: Value, encoding| unsafe { nat_rust_value_type(value) } == SYMBOL && encoding_number(encoding) == US_ASCII;
        return match (ascii(first, first_encoding), ascii(second, second_encoding)) {
            (true, false) => as_value(second_encoding),
            (false, true) => as_value(first_encoding),
            _ => Value::NIL,
        };
    }
    // A 7-bit string takes the other operand's encoding.
    let string = if first_string { first } else { second };
    if unsafe { crate::string_object::nat_rust_string_ascii_only(pointer(string)) } {
        return as_value(second_encoding);
    }
    Value::NIL
}

// Every encoding's number and names, primary name first, in definition order.
const ENCODING_NAMES: &[(usize, &[&CStr])] = &[
    (1, &[c"ASCII-8BIT", c"BINARY"]),
    (2, &[c"US-ASCII", c"ASCII", c"ANSI_X3.4-1968", c"646"]),
    (3, &[c"UTF-8", c"CP65001"]),
    (6, &[c"UTF-16LE"]),
    (7, &[c"UTF-16BE"]),
    (53, &[c"UTF-16"]),
    (4, &[c"UTF-32LE", c"UCS-4LE"]),
    (5, &[c"UTF-32BE", c"UCS-4BE"]),
    (54, &[c"UTF-32"]),
    (55, &[c"UTF-7", c"CP65000"]),
    (56, &[c"ISO-2022-JP", c"ISO2022-JP"]),
    (10, &[c"IBM037", c"ebcdic-cp-us"]),
    (11, &[c"IBM437", c"CP437"]),
    (12, &[c"IBM720", c"CP720"]),
    (13, &[c"IBM737", c"CP737"]),
    (14, &[c"IBM775", c"CP775"]),
    (15, &[c"IBM850", c"CP850"]),
    (16, &[c"IBM852", c"CP852"]),
    (17, &[c"IBM855", c"CP855"]),
    (18, &[c"IBM857", c"CP857"]),
    (19, &[c"IBM860", c"CP860"]),
    (20, &[c"IBM861", c"CP861"]),
    (21, &[c"IBM862", c"CP862"]),
    (22, &[c"IBM863", c"CP863"]),
    (23, &[c"IBM864", c"CP864"]),
    (24, &[c"IBM865", c"CP865"]),
    (25, &[c"IBM866", c"CP866"]),
    (26, &[c"IBM869", c"CP869"]),
    (8, &[c"Shift_JIS", c"SJIS"]),
    (9, &[c"EUC-JP", c"eucJP"]),
    (57, &[c"Big5", c"CP950"]),
    (27, &[c"ISO-8859-1", c"ISO8859-1"]),
    (28, &[c"ISO-8859-2", c"ISO8859-2"]),
    (29, &[c"ISO-8859-3", c"ISO8859-3"]),
    (30, &[c"ISO-8859-4", c"ISO8859-4"]),
    (31, &[c"ISO-8859-5", c"ISO8859-5"]),
    (32, &[c"ISO-8859-6", c"ISO8859-6"]),
    (33, &[c"ISO-8859-7", c"ISO8859-7"]),
    (34, &[c"ISO-8859-8", c"ISO8859-8"]),
    (35, &[c"ISO-8859-9", c"ISO8859-9"]),
    (36, &[c"ISO-8859-10", c"ISO8859-10"]),
    (37, &[c"ISO-8859-11", c"ISO8859-11"]),
    (38, &[c"ISO-8859-13", c"ISO8859-13"]),
    (39, &[c"ISO-8859-14", c"ISO8859-14"]),
    (40, &[c"ISO-8859-15", c"ISO8859-15"]),
    (41, &[c"ISO-8859-16", c"ISO8859-16"]),
    (42, &[c"KOI8-R", c"CP878"]),
    (43, &[c"KOI8-U"]),
    (44, &[c"Windows-1250", c"CP1250"]),
    (45, &[c"Windows-1251", c"CP1251"]),
    (46, &[c"Windows-1252", c"CP1252"]),
    (47, &[c"Windows-1253", c"CP1253"]),
    (48, &[c"Windows-1254", c"CP1254"]),
    (49, &[c"Windows-1255", c"CP1255"]),
    (50, &[c"Windows-1256", c"CP1256"]),
    (51, &[c"Windows-1257", c"CP1257"]),
    (52, &[c"Windows-1258", c"CP1258"]),
];

// Defines Encoding's constants for one name, following CRuby's
// set_encoding_const: a valid constant name is used as is, other names have
// their first letter capitalized and other characters replaced with `_`, and
// names with lowercase letters also get an all-uppercase constant.
fn encoding_constant_names(name: &CStr, mut define: impl FnMut(*const core::ffi::c_char)) {
    const LIMIT: usize = 63;
    let mut buffer = [0u8; LIMIT + 1];
    let mut length: usize = 0;
    let mut index: usize = 0;
    let byte_at = |index: usize| unsafe { name.as_ptr().cast::<u8>().wrapping_add(index).read() };
    while byte_at(index) != 0 {
        if index >= LIMIT {
            return;
        }
        if let Some(slot) = buffer.get_mut(index) {
            *slot = byte_at(index);
        }
        length = length.wrapping_add(1);
        index = index.wrapping_add(1);
    }
    let first = buffer.first().copied().unwrap_or(0);
    if first.is_ascii_digit() || length == 0 {
        return;
    }
    let mut has_lower = false;
    let mut has_upper = false;
    let mut valid = false;
    if first.is_ascii_uppercase() {
        has_upper = true;
        let mut position: usize = 1;
        let mut constant = true;
        while position < length {
            let byte = buffer.get(position).copied().unwrap_or(0);
            if !(byte.is_ascii_alphanumeric() || byte == b'_') {
                constant = false;
                break;
            }
            if byte.is_ascii_lowercase() {
                has_lower = true;
            }
            position = position.wrapping_add(1);
        }
        if constant {
            valid = true;
            define(buffer.as_ptr().cast());
        }
    }
    if valid && !has_lower {
        return;
    }
    let mut position: usize = 0;
    while position < length {
        let byte = buffer.get(position).copied().unwrap_or(0);
        if byte.is_ascii_lowercase() {
            has_lower = true;
        }
        if byte.is_ascii_uppercase() {
            has_upper = true;
        }
        position = position.wrapping_add(1);
    }
    if !valid {
        if let Some(slot) = buffer.first_mut() {
            *slot = slot.to_ascii_uppercase();
        }
        let mut position: usize = 0;
        while let Some(slot) = buffer.get_mut(position) {
            if position >= length {
                break;
            }
            if !slot.is_ascii_alphanumeric() {
                *slot = b'_';
            }
            position = position.wrapping_add(1);
        }
        if has_upper {
            define(buffer.as_ptr().cast());
        }
    }
    if has_lower {
        let mut position: usize = 0;
        while let Some(slot) = buffer.get_mut(position) {
            if position >= length {
                break;
            }
            *slot = slot.to_ascii_uppercase();
            position = position.wrapping_add(1);
        }
        define(buffer.as_ptr().cast());
    }
}

/// Creates every encoding through `create`, then defines its constants
/// through `define`.
///
/// # Safety
///
/// Both callbacks are safe to call with the given context.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_define_encodings(
    context: *mut core::ffi::c_void,
    define: unsafe extern "C" fn(*mut core::ffi::c_void, *const core::ffi::c_char, *mut core::ffi::c_void),
) {
    extern "C" {
        fn abort() -> !;
    }
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Encoding) };
    let mut entry: usize = 0;
    while let Some(&(number, names)) = ENCODING_NAMES.get(entry) {
        let encoding = match crate::object::allocate_object(klass, ENCODING_TYPE, ENCODING_SIZE, core::ptr::null_mut()) {
            Ok(cell) => cell,
            Err(_) => unsafe { abort() },
        };
        unsafe {
            encoding.cast::<u8>().wrapping_add(ENCODING_NUMBER_OFFSET).cast::<usize>().write(number);
        }
        if let Some(slot) = unsafe { (*core::ptr::addr_of_mut!(ENCODINGS)).get_mut(number) } {
            *slot = encoding.cast();
        }
        let mut index: usize = 0;
        while let Some(name) = names.get(index) {
            encoding_constant_names(name, |constant| unsafe { define(context, constant, encoding.cast()) });
            index = index.wrapping_add(1);
        }
        entry = entry.wrapping_add(1);
    }
}

// The Encoding objects by number, and the default encodings by kind
// (external, internal, locale, filesystem). The Encoding constants keep
// them alive.
static mut ENCODINGS: [*mut core::ffi::c_void; 128] = [core::ptr::null_mut(); 128];
static mut DEFAULTS: [*mut core::ffi::c_void; 4] = [core::ptr::null_mut(); 4];

/// The Encoding object for an encoding number.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_object(number: usize) -> *mut core::ffi::c_void {
    unsafe { (*core::ptr::addr_of!(ENCODINGS)).get(number).copied().unwrap_or(core::ptr::null_mut()) }
}

/// A default encoding, or null when it isn't set.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_default(kind: u8) -> *mut core::ffi::c_void {
    unsafe { (*core::ptr::addr_of!(DEFAULTS)).get(usize::from(kind)).copied().unwrap_or(core::ptr::null_mut()) }
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_set_default(kind: u8, encoding: *mut core::ffi::c_void) {
    if let Some(slot) = unsafe { (*core::ptr::addr_of_mut!(DEFAULTS)).get_mut(usize::from(kind)) } {
        *slot = encoding;
    }
}

const ASCII_8BIT: usize = 1;
const DEFAULT_EXTERNAL: u8 = 0;
const DEFAULT_INTERNAL: u8 = 1;

#[no_mangle]
pub(crate) extern "C" fn nat_rust_binary_encoding() -> *mut core::ffi::c_void {
    nat_rust_encoding_object(ASCII_8BIT)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_ascii_encoding() -> *mut core::ffi::c_void {
    nat_rust_encoding_object(US_ASCII)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_undump_utf8_encoding() -> *mut core::ffi::c_void {
    nat_rust_encoding_object(UTF_8)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_default_internal_encoding() -> *mut core::ffi::c_void {
    nat_rust_encoding_default(DEFAULT_INTERNAL)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_converter_default_internal() -> *mut core::ffi::c_void {
    nat_rust_encoding_default(DEFAULT_INTERNAL)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_default_symbol_encoding(ascii: bool) -> *mut core::ffi::c_void {
    nat_rust_encoding_object(if ascii { US_ASCII } else { UTF_8 })
}

/// Whether a Symbol in `encoding` may hold non-ASCII identifier characters.
///
/// # Safety
///
/// `encoding` must be null or a live Encoding.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_symbol_allows_non_ascii(encoding: *mut core::ffi::c_void) -> bool {
    if encoding.is_null() {
        return false;
    }
    let number = unsafe { crate::string_object::encoding_number(encoding) };
    number != ASCII_8BIT && is_ascii_compatible(number) && !is_dummy(number)
}

/// The encoding String#inspect writes in: the default internal, else the
/// default external, else UTF-8, using US-ASCII when that isn't ASCII
/// compatible.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_inspect_encoding() -> *mut core::ffi::c_void {
    let mut encoding = nat_rust_encoding_default(DEFAULT_INTERNAL);
    if encoding.is_null() {
        encoding = nat_rust_encoding_default(DEFAULT_EXTERNAL);
    }
    if encoding.is_null() {
        return nat_rust_encoding_object(UTF_8);
    }
    if is_ascii_compatible(unsafe { crate::string_object::encoding_number(encoding) }) { encoding } else { nat_rust_encoding_object(US_ASCII) }
}

// An Encoding is an object header followed by its number. Rust lays the
// object out itself; its names come from ENCODING_NAMES.
pub(crate) const ENCODING_NUMBER_OFFSET: usize = 48;
const ENCODING_SIZE: usize = ENCODING_NUMBER_OFFSET + core::mem::size_of::<usize>();
const ENCODING_TYPE: core::ffi::c_int = 7;

/// The name of an encoding at `index`, or null past its last name.
#[no_mangle]
pub(crate) extern "C" fn nat_rust_encoding_name_at(number: usize, index: usize) -> *const core::ffi::c_char {
    let mut entry: usize = 0;
    while let Some(&(candidate, names)) = ENCODING_NAMES.get(entry) {
        if candidate == number {
            return names.get(index).map_or(core::ptr::null(), |name| name.as_ptr());
        }
        entry = entry.wrapping_add(1);
    }
    core::ptr::null()
}

/// The number of an Encoding object.
///
/// # Safety
///
/// `encoding` must be a live Encoding.
#[no_mangle]
unsafe extern "C" fn nat_rust_encoding_num(encoding: *const core::ffi::c_void) -> usize {
    unsafe { crate::string_object::encoding_number(encoding) }
}

// Encoding's Ruby methods, computed from ENCODING_NAMES and the encoding's
// number. The default encodings stay in the native EncodingObject statics.
pub(crate) use methods::{encoding_named, find as find_encoding, special_encoding};

/// The encoding with this NUL-terminated name, ignoring case, or null.
///
/// # Safety
///
/// `name` must be a NUL-terminated string.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_encoding_named(name: *const core::ffi::c_char) -> *mut core::ffi::c_void {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    encoding_named(name.cast(), unsafe { strlen(name) })
}

pub(crate) mod methods {
    use super::{is_ascii_compatible, is_dummy, ENCODING_NAMES};
    use crate::{rust_method::rust_method, send_with_arguments, RubyResult, Value};
    use core::ffi::{c_char, c_void, CStr};

    type Ne = *mut c_void;

    // Keep in sync with EncodingObject::default_external and friends.
    const EXTERNAL: u8 = 0;
    const INTERNAL: u8 = 1;
    const LOCALE: u8 = 2;
    const FILESYSTEM: u8 = 3;

    use super::{nat_rust_encoding_default, nat_rust_encoding_object, nat_rust_encoding_set_default};

    extern "C" {
        fn nl_langinfo(item: core::ffi::c_int) -> *const c_char;
        fn strlen(text: *const c_char) -> usize;
    }

    #[cfg(target_os = "macos")]
    const CODESET: core::ffi::c_int = 0;
    #[cfg(not(target_os = "macos"))]
    const CODESET: core::ffi::c_int = 14;

    fn number_of(encoding: Value) -> usize {
        unsafe { crate::string_object::encoding_number(encoding.to_bits() as *const c_void) }
    }

    fn encoding(number: usize) -> Value {
        Value::from_bits(nat_rust_encoding_object(number) as u64)
    }

    fn default(kind: u8) -> Value {
        let encoding = nat_rust_encoding_default(kind);
        if encoding.is_null() { Value::NIL } else { Value::from_bits(encoding as u64) }
    }

    fn names_of(number: usize) -> &'static [&'static CStr] {
        let mut index = 0;
        while let Some(&(entry, names)) = ENCODING_NAMES.get(index) {
            if entry == number {
                return names;
            }
            index = index.wrapping_add(1);
        }
        &[]
    }

    fn string(text: &CStr, ne: Ne) -> RubyResult<Value> {
        crate::format_start(text, ne)
    }

    fn push(env: *mut c_void, array: Value, value: Value, ne: Ne) -> RubyResult<()> {
        send_with_arguments(env, array, c"<<", &[value], ne).map(|_| ())
    }

    fn new_array(ne: Ne) -> RubyResult<Value> {
        crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array)
    }

    // The encoding's names, then "locale", "external", "filesystem", and
    // "internal" when it is that default.
    fn names(env: *mut c_void, encoding: Value, ne: Ne) -> RubyResult<Value> {
        let array = new_array(ne)?;
        let names = names_of(number_of(encoding));
        let mut index = 0;
        while let Some(name) = names.get(index) {
            push(env, array, string(name, ne)?, ne)?;
            index = index.wrapping_add(1);
        }
        let markers: [(u8, &CStr); 4] =
            [(LOCALE, c"locale"), (EXTERNAL, c"external"), (FILESYSTEM, c"filesystem"), (INTERNAL, c"internal")];
        let mut marker = 0;
        while let Some(&(kind, name)) = markers.get(marker) {
            if default(kind).to_bits() == encoding.to_bits() {
                push(env, array, string(name, ne)?, ne)?;
            }
            marker = marker.wrapping_add(1);
        }
        Ok(array)
    }

    fn primary_name(encoding: Value, ne: Ne) -> RubyResult<Value> {
        match names_of(number_of(encoding)).first() {
            Some(name) => string(name, ne),
            None => string(c"", ne),
        }
    }

    fn inspect(env: *mut c_void, encoding: Value, ne: Ne) -> RubyResult<Value> {
        let number = number_of(encoding);
        let output = string(if number == super::BINARY_NUMBER { c"#<Encoding:BINARY (" } else { c"#<Encoding:" }, ne)?;
        push(env, output, primary_name(encoding, ne)?, ne)?;
        let suffix = if number == super::BINARY_NUMBER {
            c")>"
        } else if is_dummy(number) {
            c" (dummy)>"
        } else {
            c">"
        };
        push(env, output, string(suffix, ne)?, ne)?;
        Ok(output)
    }

    fn list(ne: Ne, env: *mut c_void) -> RubyResult<Value> {
        let array = new_array(ne)?;
        let mut number: usize = 1;
        while number <= ENCODING_NAMES.len() {
            push(env, array, encoding(number), ne)?;
            number = number.wrapping_add(1);
        }
        Ok(array)
    }

    fn equal_ignoring_case(name: &CStr, text: *const u8, length: usize) -> bool {
        let bytes = name.as_ptr().cast::<u8>();
        let mut index: usize = 0;
        loop {
            let left = unsafe { bytes.wrapping_add(index).read() };
            if index == length {
                return left == 0;
            }
            if left == 0 {
                return false;
            }
            let right = unsafe { text.wrapping_add(index).read() };
            if !left.eq_ignore_ascii_case(&right) {
                return false;
            }
            index = index.wrapping_add(1);
        }
    }

    // The default an alias like "external" names, case-insensitively. An
    // unset default internal is nil.
    pub(crate) fn special_encoding(bytes: *const u8, length: usize) -> Option<Value> {
        let specials: [(&CStr, u8); 4] =
            [(c"internal", INTERNAL), (c"external", EXTERNAL), (c"locale", LOCALE), (c"filesystem", FILESYSTEM)];
        let mut special = 0;
        while let Some(&(word, kind)) = specials.get(special) {
            if equal_ignoring_case(word, bytes, length) {
                return Some(default(kind));
            }
            special = special.wrapping_add(1);
        }
        None
    }

    /// The encoding with this name, ignoring case, or null.
    pub(crate) fn encoding_named(bytes: *const u8, length: usize) -> *mut c_void {
        let mut entry = 0;
        while let Some(&(number, names)) = ENCODING_NAMES.get(entry) {
            let mut index = 0;
            while let Some(candidate) = names.get(index) {
                if equal_ignoring_case(candidate, bytes, length) {
                    return encoding(number).to_bits() as *mut c_void;
                }
                index = index.wrapping_add(1);
            }
            entry = entry.wrapping_add(1);
        }
        core::ptr::null_mut()
    }

    // Encoding.find(name): an Encoding, a special name ("external",
    // "internal", "locale", "filesystem"), or any name, ignoring case.
    pub(crate) fn find(env: *mut c_void, name: Value, ne: Ne) -> RubyResult<Value> {
        if unsafe { crate::object::is_encoding(name) } {
            return Ok(name);
        }
        let text = crate::value::coerce_value(env, name, crate::value::ValueConversion::String, ne)?;
        let pointer = text.to_bits() as *mut c_void;
        let (bytes, length) = unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) };
        if let Some(found) = special_encoding(bytes, length) {
            return Ok(found);
        }
        let found = encoding_named(bytes, length);
        if !found.is_null() {
            return Ok(Value::from_bits(found as u64));
        }
        let message = string(c"unknown encoding name - ", ne)?;
        push(env, message, send_with_arguments(env, name, c"to_s", &[], ne)?, ne)?;
        let class = crate::top_level_constant(env, c"ArgumentError", ne)?;
        let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
        unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) }
    }

    fn set_default(env: *mut c_void, kind: u8, value: Value, ne: Ne) -> RubyResult<Value> {
        if value.is_nil() {
            if kind == EXTERNAL {
                return crate::integer_methods::integer_error(env, c"ArgumentError", c"default external cannot be nil", ne);
            }
            nat_rust_encoding_set_default(kind, core::ptr::null_mut());
            return Ok(Value::NIL);
        }
        let found = if unsafe { crate::object::is_encoding(value) } {
            value
        } else {
            let name = crate::value::coerce_value(env, value, crate::value::ValueConversion::String, ne)?;
            find(env, name, ne)?
        };
        let pointer = if found.is_nil() { core::ptr::null_mut() } else { found.to_bits() as *mut c_void };
        nat_rust_encoding_set_default(kind, pointer);
        if kind == EXTERNAL {
            nat_rust_encoding_set_default(FILESYSTEM, pointer);
        }
        Ok(default(kind))
    }

    fn aliases(env: *mut c_void, ne: Ne) -> RubyResult<Value> {
        let hash_class = crate::top_level_constant(env, c"Hash", ne)?;
        let aliases = send_with_arguments(env, hash_class, c"new", &[], ne)?;
        let mut number: usize = 1;
        while number <= ENCODING_NAMES.len() {
            let all = names(env, encoding(number), ne)?;
            let count = crate::array_object::ArrayHandle::from_value(all).map(|handle| handle.len()).unwrap_or(0);
            if count >= 2 {
                let first = crate::array_object::ArrayHandle::from_value(all).and_then(|handle| handle.get(0)).unwrap_or(Value::NIL);
                let mut index: usize = 1;
                while index < count {
                    let alias = crate::array_object::ArrayHandle::from_value(all).and_then(|handle| handle.get(index)).unwrap_or(Value::NIL);
                    let original = send_with_arguments(env, first, c"dup", &[], ne)?;
                    send_with_arguments(env, aliases, c"[]=", &[alias, original], ne)?;
                    index = index.wrapping_add(1);
                }
            }
            number = number.wrapping_add(1);
        }
        Ok(aliases)
    }

    fn name_list(env: *mut c_void, ne: Ne) -> RubyResult<Value> {
        let array = new_array(ne)?;
        let mut number: usize = 1;
        while number <= ENCODING_NAMES.len() {
            send_with_arguments(env, array, c"concat", &[names(env, encoding(number), ne)?], ne)?;
            number = number.wrapping_add(1);
        }
        Ok(array)
    }

    fn locale_charmap(ne: Ne) -> RubyResult<Value> {
        let codeset = unsafe { nl_langinfo(CODESET) };
        let length = if codeset.is_null() { 0 } else { unsafe { strlen(codeset) } };
        crate::string_object::string_from_bytes(codeset.cast(), length, unsafe { crate::string_object::nat_rust_ascii_encoding() }, ne)
    }

    rust_method!(nat_rust_encoding_aliases, |env, _, _, _, _, ne| aliases(env, ne));
    rust_method!(nat_rust_encoding_default_external, |_, _, _, _, _, _| Ok(default(EXTERNAL)));
    rust_method!(nat_rust_encoding_set_default_external, |env, _, args, _, _, ne| set_default(env, EXTERNAL, args.get(0), ne));
    rust_method!(nat_rust_encoding_default_internal, |_, _, _, _, _, _| Ok(default(INTERNAL)));
    rust_method!(nat_rust_encoding_set_default_internal, |env, _, args, _, _, ne| set_default(env, INTERNAL, args.get(0), ne));
    rust_method!(nat_rust_encoding_locale_charmap, |_, _, _, _, _, ne| locale_charmap(ne));
    rust_method!(nat_rust_encoding_find, |env, _, args, _, _, ne| find(env, args.get(0), ne));
    rust_method!(nat_rust_encoding_compatible_p, |env, _, args, _, _, _| {
        Ok(unsafe { super::nat_rust_compatible_value_encodings(env, args.get(0), args.get(1)) })
    });
    rust_method!(nat_rust_encoding_list, |env, _, _, _, _, ne| list(ne, env));
    rust_method!(nat_rust_encoding_name_list, |env, _, _, _, _, ne| name_list(env, ne));
    rust_method!(nat_rust_encoding_ascii_compatible_p, |_, encoding, _, _, _, _| {
        Ok(Value::from_bool(is_ascii_compatible(number_of(encoding))))
    });
    rust_method!(nat_rust_encoding_dummy_p, |_, encoding, _, _, _, _| Ok(Value::from_bool(is_dummy(number_of(encoding)))));
    rust_method!(nat_rust_encoding_inspect, |env, encoding, _, _, _, ne| inspect(env, encoding, ne));
    rust_method!(nat_rust_encoding_names, |env, encoding, _, _, _, ne| names(env, encoding, ne));
    rust_method!(nat_rust_encoding_name, |_, encoding, _, _, _, ne| primary_name(encoding, ne));

    /// Finds the locale's encoding and makes it the default external and
    /// filesystem encoding, at startup.
    ///
    /// # Safety
    ///
    /// The environment is live and both outcome slots are writable.
    #[no_mangle]
    pub(crate) unsafe extern "C" fn nat_rust_encoding_initialize_defaults(env: *mut c_void, ne: Ne, payload: *mut u64) -> crate::Status {
        let outcome = (|| {
            let charmap = locale_charmap(ne)?;
            let locale = find(env, charmap, ne)?;
            let pointer = locale.to_bits() as *mut c_void;
            nat_rust_encoding_set_default(LOCALE, pointer);
            nat_rust_encoding_set_default(EXTERNAL, pointer);
            nat_rust_encoding_set_default(FILESYSTEM, pointer);
            Ok(locale)
        })();
        unsafe { crate::write_value_outcome(outcome, payload) }
    }
}

const BINARY_NUMBER: usize = 1;

/// The encoding of a String, Symbol, or Regexp, an Encoding itself, or null
/// for any other value.
pub(crate) fn nat_rust_value_encoding(_env: *mut core::ffi::c_void, value: crate::Value) -> *mut core::ffi::c_void {
    use crate::object::{nat_rust_value_type, ENCODING, REGEXP, STRING, SYMBOL};
    match unsafe { nat_rust_value_type(value) } {
        STRING => unsafe { crate::string_object::string_encoding(value.to_bits() as *mut core::ffi::c_void) },
        ENCODING => value.to_bits() as *mut core::ffi::c_void,
        SYMBOL => crate::symbol_object::symbol_encoding(value),
        REGEXP => crate::regexp_object::regexp_value_encoding(value),
        _ => core::ptr::null_mut(),
    }
}
