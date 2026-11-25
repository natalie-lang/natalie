// Shift_JIS, EUC-JP, and Big5 decoding and Unicode conversion.
//
// Conversions follow the WHATWG Encoding Standard, with the exceptions CRuby
// makes. A multibyte codepoint packs its bytes big-endian into one integer.

use super::cjk_tables::{BIG5, JIS0208, JIS0212};

// Keep these numbers in sync with Encoding in encodings.hpp.
const SHIFT_JIS: usize = 8;
const EUC_JP: usize = 9;
const BIG5_ENCODING: usize = 57;

const BIG5_TRAILS_PER_LEAD: usize = 157;
// Half-width katakana bytes 0xA1..=0xDF map to U+FF61..=U+FF9F.
const KATAKANA_OFFSET: i64 = 0xFF61 - 0xA1;
// Shift_JIS pointers 8836..=10715 map to the private use area from U+E000.
const PRIVATE_USE_OFFSET: i64 = 0xE000 - 8836;
// Pointers for the HKSCS leads 0x81..=0xA0 are all unassigned.
const BIG5_FIRST_POINTER: usize = (0xA1 - 0x81) * BIG5_TRAILS_PER_LEAD;

/// # Safety
///
/// The index must be within the buffer.
unsafe fn byte(bytes: *const u8, index: usize) -> u8 {
    unsafe { bytes.wrapping_add(index).read() }
}

fn within(value: i64, low: i64, high: i64) -> bool {
    value >= low && value <= high
}

fn table_get(table: &[i32], pointer: i64) -> i64 {
    if pointer < 0 {
        return -1;
    }
    table.get(pointer as usize).map_or(-1, |&codepoint| codepoint as i64)
}

fn table_find(table: &[i32], start: usize, codepoint: i64) -> Option<usize> {
    let mut index = start;
    while let Some(&entry) = table.get(index) {
        if entry as i64 == codepoint {
            return Some(index);
        }
        index = index.wrapping_add(1);
    }
    None
}

fn table_find_last(table: &[i32], codepoint: i64) -> Option<usize> {
    let mut index = table.len();
    while index > 0 {
        index = index.wrapping_sub(1);
        if table.get(index).is_some_and(|&entry| entry as i64 == codepoint) {
            return Some(index);
        }
    }
    None
}

fn sjis_lead(value: i64) -> bool {
    within(value, 0x81, 0x9F) || within(value, 0xE0, 0xFC)
}

fn sjis_trail(value: i64) -> bool {
    within(value, 0x40, 0xFC) && value != 0x7F
}

fn sjis_single(value: i64) -> bool {
    within(value, 0, 0x7F) || within(value, 0xA1, 0xDF)
}

fn euc_byte(value: i64) -> bool {
    within(value, 0xA1, 0xFE)
}

fn big5_lead(value: i64) -> bool {
    within(value, 0xA1, 0xFE)
}

fn big5_trail(value: i64) -> bool {
    within(value, 0x40, 0x7E) || within(value, 0xA1, 0xFE)
}

fn valid_codepoint(encoding: usize, codepoint: i64) -> bool {
    match encoding {
        SHIFT_JIS => {
            if sjis_single(codepoint) {
                return true;
            }
            let lead = (codepoint & 0xFF00) >> 8;
            (within(lead, 0x81, 0x9F) || within(lead, 0xE0, 0xFD)) && sjis_trail(codepoint & 0xFF)
        }
        EUC_JP => {
            if codepoint < 0 || codepoint > 0x8FFEFE {
                return false;
            }
            if codepoint <= 0x7F {
                return true;
            }
            let last = codepoint & 0xFF;
            let middle = (codepoint & 0xFF00) >> 8;
            let first = (codepoint & 0xFF0000) >> 16;
            if first == 0 && euc_byte(last) && last != 0x8E {
                return within(middle, 0xA1, 0xFE) || middle == 0x8E;
            }
            (euc_byte(first) && euc_byte(middle)) || (first == 0x8F && euc_byte(middle) && euc_byte(last))
        }
        _ => within(codepoint, 0, 0x7F) || (big5_lead((codepoint & 0xFF00) >> 8) && big5_trail(codepoint & 0xFF)),
    }
}

fn in_range(encoding: usize, codepoint: i64) -> bool {
    let highest = match encoding {
        SHIFT_JIS => 0xFD39,
        EUC_JP => 0x8FFEFE,
        _ => 0xFEFE,
    };
    within(codepoint, 0, highest)
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn next_char(encoding: usize, bytes: *const u8, length: usize, index: &mut usize) -> (bool, usize) {
    let start = *index;
    if start >= length {
        return (true, 0);
    }
    let first = unsafe { byte(bytes, start) } as i64;
    let at = |offset: usize| (unsafe { byte(bytes, start.wrapping_add(offset)) }) as i64;
    let truncated = |index: &mut usize| {
        *index = length;
        (false, length.wrapping_sub(start))
    };
    match encoding {
        EUC_JP => {
            let size: usize = if first < 0x80 {
                *index = start.wrapping_add(1);
                return (true, 1);
            } else if first == 0x8E || euc_byte(first) {
                2
            } else if first == 0x8F {
                3
            } else {
                *index = start.wrapping_add(1);
                return (false, 1);
            };
            if start.wrapping_add(size) > length {
                return truncated(index);
            }
            if !euc_byte(at(1)) || (size == 3 && !euc_byte(at(2))) {
                *index = start.wrapping_add(1);
                return (false, 1);
            }
            *index = start.wrapping_add(size);
            (true, size)
        }
        _ => {
            let (lead, trail, single): (fn(i64) -> bool, fn(i64) -> bool, fn(i64) -> bool) = if encoding == SHIFT_JIS {
                (sjis_lead, sjis_trail, sjis_single)
            } else {
                (big5_lead, big5_trail, |value| within(value, 0, 0x7F))
            };
            if !lead(first) {
                *index = start.wrapping_add(1);
                return (single(first), 1);
            }
            if start.wrapping_add(1) >= length {
                return truncated(index);
            }
            if trail(at(1)) {
                *index = start.wrapping_add(2);
                return (true, 2);
            }
            *index = start.wrapping_add(1);
            (false, 1)
        }
    }
}

/// Onigmo's EUC-JP character length: the byte count, -1 for an invalid
/// sequence, or -1 - n when n more bytes are needed.
///
/// # Safety
///
/// The buffer holds `end` readable bytes and `start` is within it.
unsafe fn euc_sequence_length(bytes: *const u8, start: usize, end: usize) -> i64 {
    let first = unsafe { byte(bytes, start) } as i64;
    let size: usize = if first < 0x80 {
        return 1;
    } else if first == 0x8F {
        3
    } else if first == 0x8E || euc_byte(first) {
        2
    } else {
        return -1;
    };
    let mut position: usize = 1;
    while position < size {
        let offset = start.wrapping_add(position);
        if offset >= end {
            return (-1i64).wrapping_sub(size.wrapping_sub(position) as i64);
        }
        if !euc_byte(unsafe { byte(bytes, offset) } as i64) {
            return -1;
        }
        position = position.wrapping_add(1);
    }
    size as i64
}

/// Find the start of the character containing the byte at `target`, as
/// Onigmo's EUC-JP `left_adjust_char_head` does for MRI.
///
/// # Safety
///
/// The buffer holds `end` readable bytes and `target` is within it.
unsafe fn euc_left_adjust(bytes: *const u8, end: usize, target: usize) -> usize {
    let mut head = target;
    while head > 0 && euc_byte(unsafe { byte(bytes, head) } as i64) {
        head = head.wrapping_sub(1);
    }
    let size = unsafe { euc_sequence_length(bytes, head, end) };
    let head = head as i64;
    let target = target as i64;
    if head.wrapping_add(size) > target {
        return head as usize;
    }
    let after = head.wrapping_add(size);
    after.wrapping_add(target.wrapping_sub(after) & !1) as usize
}

/// # Safety
///
/// The buffer holds at least `*index` readable bytes.
unsafe fn prev_char(encoding: usize, bytes: *const u8, index: &mut usize) -> (bool, usize) {
    if *index == 0 {
        return (true, 0);
    }
    *index = index.wrapping_sub(1);
    let last = unsafe { byte(bytes, *index) } as i64;
    let end = index.wrapping_add(1);
    let mut start = *index;
    if encoding == EUC_JP {
        if last <= 0x7F {
            return (true, 1);
        }
        start = unsafe { euc_left_adjust(bytes, end, *index) };
        let mut next = start;
        let (valid, size) = unsafe { next_char(encoding, bytes, end, &mut next) };
        *index = start;
        let length = end.wrapping_sub(start);
        return (valid && size == length, length);
    }
    // A trail byte can also be a lead or an ASCII byte, so the byte before
    // it does not decide where the character starts. Back up over bytes that
    // could be leads to reach a known boundary, then parse forward, as
    // Onigmo does.
    let lead: fn(i64) -> bool = if encoding == SHIFT_JIS { sjis_lead } else { big5_lead };
    let trail: fn(i64) -> bool = if encoding == SHIFT_JIS { sjis_trail } else { big5_trail };
    if encoding != EUC_JP && trail(last) {
        while start > 0 && lead(unsafe { byte(bytes, start.wrapping_sub(1)) } as i64) {
            start = start.wrapping_sub(1);
        }
    }
    loop {
        let mut next = start;
        let (valid, size) = unsafe { next_char(encoding, bytes, end, &mut next) };
        if next >= end {
            *index = start;
            return (valid, size);
        }
        start = next;
    }
}

fn sjis_to_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) || codepoint == 0x80 {
        return codepoint;
    }
    match codepoint {
        0x815C => return 0x2014,
        0x8160 => return 0x301C,
        0x8161 => return 0x2016,
        0x817C => return 0x2212,
        0x8191 => return 0xA2,
        0x8192 => return 0xA3,
        0x81CA => return 0xAC,
        _ => {}
    }
    if within(codepoint, 0x8740, 0x879C) || codepoint >= 0xED40 {
        return -1;
    }
    if within(codepoint, 0xA1, 0xDF) {
        return codepoint.wrapping_add(KATAKANA_OFFSET);
    }
    let lead = (codepoint & 0xFF00) >> 8;
    let trail = codepoint & 0xFF;
    if !sjis_lead(lead) {
        return -1;
    }
    if !(within(trail, 0x40, 0x7E) || within(trail, 0x80, 0xFC)) {
        return -1;
    }
    let offset = if trail < 0x7F { 0x40 } else { 0x41 };
    let lead_offset = if lead < 0xA0 { 0x81 } else { 0xC1 };
    let pointer = lead.wrapping_sub(lead_offset).wrapping_mul(188).wrapping_add(trail).wrapping_sub(offset);
    if within(pointer, 8836, 10715) {
        return pointer.wrapping_add(PRIVATE_USE_OFFSET);
    }
    table_get(&JIS0208, pointer)
}

fn sjis_from_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) || codepoint == 0x80 {
        return codepoint;
    }
    let special = match codepoint {
        0xA2 => 0x8191,
        0xA3 => 0x8192,
        0xAC => 0x81CA,
        0x2014 => 0x815C,
        0x2016 => 0x8161,
        0x221A => 0x81E3,
        0x2220 => 0x81DA,
        0x2229 => 0x81BF,
        0x222A => 0x81BE,
        0x222B => 0x81E7,
        0x2235 => 0x81E6,
        0x2252 => 0x81E0,
        0x2261 => 0x81DF,
        0x22A5 => 0x81DB,
        0x301C => 0x8160,
        0x00A5 => 0x5C,
        0x203E => 0x7E,
        _ => -1,
    };
    if special != -1 {
        return special;
    }
    if within(codepoint, 0xFF61, 0xFF9F) {
        return codepoint.wrapping_sub(KATAKANA_OFFSET);
    }
    let codepoint = if codepoint == 0x2212 { 0xFF0D } else { codepoint };
    let Some(pointer) = table_find_last(&JIS0208, codepoint) else {
        return -1;
    };
    let lead = pointer / 188;
    let trail = pointer % 188;
    let lead_offset = if lead < 0x1F { 0x81 } else { 0xC1 };
    let offset = if trail < 0x3F { 0x40 } else { 0x41 };
    ((lead.wrapping_add(lead_offset) as i64) << 8).wrapping_add(trail.wrapping_add(offset) as i64)
}

fn euc_to_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) {
        return codepoint;
    }
    if within(codepoint, 0xADA1, 0xADFC) || within(codepoint, 0xF9A1, 0xFCFE) {
        return -1;
    }
    match codepoint {
        0xA1BD => return 0x2014,
        0xA1C1 => return 0x301C,
        0xA1C2 => return 0x2016,
        0xA1DD => return 0x2212,
        0xA1F1 => return 0xA2,
        0xA1F2 => return 0xA3,
        0xA2CC => return 0xAC,
        0x8FA2B7 => return 0x7E,
        _ => {}
    }
    let first = (codepoint & 0xFF0000) >> 16;
    let second = (codepoint & 0xFF00) >> 8;
    let third = codepoint & 0xFF;
    if first == 0 && second == 0 {
        return -1;
    }
    let mut position: u8 = if first == 0 { 1 } else { 0 };
    let mut jis0212 = false;
    let mut lead = 0;
    while position < 3 {
        let value = match position {
            0 => first,
            1 => second,
            _ => third,
        };
        position = position.wrapping_add(1);
        if lead == 0x8E && within(value, 0xA1, 0xDF) {
            return value.wrapping_add(KATAKANA_OFFSET);
        }
        if lead == 0x8F && euc_byte(value) {
            jis0212 = true;
            lead = value;
            continue;
        }
        if lead != 0 {
            if !euc_byte(lead) || !euc_byte(value) {
                return -1;
            }
            let pointer = lead.wrapping_sub(0xA1).wrapping_mul(94).wrapping_add(value).wrapping_sub(0xA1);
            return table_get(if jis0212 { &JIS0212 } else { &JIS0208 }, pointer);
        }
        if value == 0x8E || value == 0x8F || euc_byte(value) {
            lead = value;
        }
    }
    -1
}

fn euc_from_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) {
        return codepoint;
    }
    let special = match codepoint {
        0x2014 => 0xA1BD,
        0x301C => 0xA1C1,
        0x2016 => 0xA1C2,
        0x2212 => 0xA1DD,
        0xA2 => 0xA1F1,
        0xA3 => 0xA1F2,
        0xAC => 0xA2CC,
        0x7E => 0x8FA2B7,
        0x00A5 => 0x5C,
        0x203E => 0x7E,
        _ => -1,
    };
    if special != -1 {
        return special;
    }
    if within(codepoint, 0xFF61, 0xFF9F) {
        return codepoint.wrapping_sub(KATAKANA_OFFSET) | 0x8E00;
    }
    let pack = |pointer: usize| {
        let lead = (pointer / 94).wrapping_add(0xA1) as i64;
        let trail = (pointer % 94).wrapping_add(0xA1) as i64;
        (lead << 8) | trail
    };
    // CRuby prefers JIS X 0212 when a character appears in both tables.
    if let Some(pointer) = table_find(&JIS0212, 0, codepoint) {
        return (0x8F << 16) | pack(pointer);
    }
    table_find(&JIS0208, 0, codepoint).map_or(-1, pack)
}

fn big5_to_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) {
        return codepoint;
    }
    let lead = (codepoint & 0xFF00) >> 8;
    let trail = codepoint & 0xFF;
    if !within(lead, 0x81, 0xFE) || !big5_trail(trail) {
        return -1;
    }
    let offset = if trail < 0x7F { 0x40 } else { 0x62 };
    let pointer = lead.wrapping_sub(0x81).wrapping_mul(BIG5_TRAILS_PER_LEAD as i64).wrapping_add(trail).wrapping_sub(offset);
    table_get(&BIG5, pointer)
}

fn big5_from_unicode(codepoint: i64) -> i64 {
    if within(codepoint, 0, 0x7F) {
        return codepoint;
    }
    // U+5341 and U+5345 appear twice in the index. CRuby uses the later
    // pointer for these and the first pointer for every other duplicate.
    match codepoint {
        0x5341 => return 0xA451,
        0x5345 => return 0xA4CA,
        _ => {}
    }
    let Some(pointer) = table_find(&BIG5, BIG5_FIRST_POINTER, codepoint) else {
        return -1;
    };
    let lead = (pointer / BIG5_TRAILS_PER_LEAD).wrapping_add(0x81) as i64;
    let remainder = pointer % BIG5_TRAILS_PER_LEAD;
    let trail = remainder.wrapping_add(if remainder < 63 { 0x40 } else { 0x62 }) as i64;
    (lead << 8) | trail
}

/// # Safety
///
/// The output has room for three bytes.
unsafe fn encode(encoding: usize, codepoint: i64, output: *mut u8) -> usize {
    let mut size: usize = 0;
    let mut push = |value: i64| {
        unsafe { output.wrapping_add(size).write(value as u8) };
        size = size.wrapping_add(1);
    };
    if encoding == EUC_JP && codepoint > 0xFFFF {
        push(codepoint >> 16);
    }
    if codepoint > 0xFF {
        push((codepoint >> 8) & 0xFF);
    }
    push(if codepoint > 0xFF { codepoint & 0xFF } else { codepoint });
    size
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
unsafe fn decode(encoding: usize, bytes: *const u8, length: usize) -> i64 {
    let at = |index| (unsafe { byte(bytes, index) }) as i64;
    match length {
        1 => at(0),
        2 => at(0) << 8 | at(1),
        3 if encoding == EUC_JP => at(0) << 16 | at(1) << 8 | at(2),
        _ => -1,
    }
}

/// # Safety
///
/// The index must be within the buffer.
unsafe fn expected_byte_count(encoding: usize, bytes: *const u8, index: usize) -> i32 {
    let first = unsafe { byte(bytes, index) } as i64;
    match encoding {
        SHIFT_JIS => if sjis_lead(first) { 2 } else { 1 },
        EUC_JP if first == 0x8F => 3,
        EUC_JP => if first == 0x8E || euc_byte(first) { 2 } else { 1 },
        _ => if big5_lead(first) { 2 } else { 1 },
    }
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_multibyte_valid_codepoint(encoding: usize, codepoint: i64) -> bool {
    valid_codepoint(encoding, codepoint)
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_multibyte_in_range(encoding: usize, codepoint: i64) -> bool {
    in_range(encoding, codepoint)
}

/// # Safety
///
/// The buffer holds `length` readable bytes. The outputs are writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_multibyte_next_char(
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
pub(crate) unsafe extern "C" fn nat_rust_multibyte_prev_char(
    encoding: usize, bytes: *const u8, index: *mut usize, size: *mut usize,
) -> bool {
    let (valid, count) = unsafe { prev_char(encoding, bytes, &mut *index) };
    unsafe { size.write(count) };
    valid
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_multibyte_to_unicode(encoding: usize, codepoint: i64) -> i64 {
    match encoding {
        SHIFT_JIS => sjis_to_unicode(codepoint),
        EUC_JP => euc_to_unicode(codepoint),
        BIG5_ENCODING => big5_to_unicode(codepoint),
        _ => -1,
    }
}

#[no_mangle]
pub(crate) extern "C" fn nat_rust_multibyte_from_unicode(encoding: usize, codepoint: i64) -> i64 {
    match encoding {
        SHIFT_JIS => sjis_from_unicode(codepoint),
        EUC_JP => euc_from_unicode(codepoint),
        BIG5_ENCODING => big5_from_unicode(codepoint),
        _ => -1,
    }
}

/// # Safety
///
/// The output has room for three bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_multibyte_encode(encoding: usize, codepoint: i64, output: *mut u8) -> usize {
    unsafe { encode(encoding, codepoint, output) }
}

/// # Safety
///
/// The buffer holds `length` readable bytes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_multibyte_decode(encoding: usize, bytes: *const u8, length: usize) -> i64 {
    unsafe { decode(encoding, bytes, length) }
}

/// # Safety
///
/// The index must be within the buffer.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_multibyte_expected_byte_count(
    encoding: usize, bytes: *const u8, index: usize,
) -> i32 {
    unsafe { expected_byte_count(encoding, bytes, index) }
}
