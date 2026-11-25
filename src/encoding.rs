// Character decoding for the encodings Natalie implements natively.
//
// Each operation reads from a byte buffer and a starting index supplied by
// the native string. Lengths and indices are in bytes.

mod cjk_tables;
mod multibyte;
mod single_byte;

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
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_utf8_next_codepoint(
    bytes: *const u8, length: usize, index: *mut usize, size: *mut i32, codepoint: *mut i64,
) -> bool {
    let decoded = unsafe { utf8_next_codepoint(bytes, length, &mut *index) };
    unsafe {
        size.write(decoded.length as i32);
        codepoint.write(decoded.codepoint);
    }
    decoded.valid
}

/// # Safety
///
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_utf8_next_char(
    bytes: *const u8, length: usize, index: *mut usize, size: *mut usize,
) -> bool {
    let (valid, count) = unsafe { utf8_next_char(bytes, length, &mut *index) };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_utf8_prev_char(bytes: *const u8, index: *mut usize, size: *mut usize) -> bool {
    let (valid, count) = unsafe { utf8_prev_char(bytes, &mut *index) };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds `length` readable bytes and the index is writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_utf8_next_grapheme_cluster(
    bytes: *const u8, length: usize, index: *mut usize,
) -> usize {
    unsafe { utf8_next_grapheme_cluster(bytes, length, &mut *index) }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_utf8_decode(bytes: *const u8, length: usize) -> i64 {
    unsafe { utf8_decode(bytes, length) }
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
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_next_char(
    bytes: *const u8, length: usize, index: *mut usize, unit: u8, big_endian: bool, size: *mut usize,
) -> bool {
    let index = unsafe { &mut *index };
    let (valid, count) = if unit == 4 {
        unsafe { utf32_next_char(bytes, length, index, big_endian) }
    } else {
        unsafe { utf16_next_char(bytes, length, index, big_endian) }
    };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_prev_char(
    bytes: *const u8, index: *mut usize, unit: u8, big_endian: bool, size: *mut usize,
) -> bool {
    let index = unsafe { &mut *index };
    let (valid, count) = if unit == 4 {
        unsafe { utf32_prev_char(bytes, index, big_endian) }
    } else {
        unsafe { utf16_prev_char(bytes, index, big_endian) }
    };
    unsafe { size.write(count) };
    valid
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_decode(bytes: *const u8, length: usize, unit: u8, big_endian: bool) -> i64 {
    if unit == 4 {
        return if length == 4 { unsafe { utf32_decode(bytes, big_endian) } } else { -1 };
    }
    unsafe { utf16_decode(bytes, length, big_endian) }
}

/// # Safety
///
/// The output has room for four bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_encode(codepoint: i64, unit: u8, big_endian: bool, output: *mut u8) -> usize {
    unsafe { wide_encode(codepoint, unit, big_endian, output) }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_expected_byte_count(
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
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_wide_is_char_boundary(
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
