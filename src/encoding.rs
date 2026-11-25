// Character decoding for the encodings Natalie implements natively.
//
// Each operation reads from a byte buffer and a starting index supplied by
// the native string. Lengths and indices are in bytes.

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
