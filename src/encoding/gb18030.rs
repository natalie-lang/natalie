use super::gb18030_tables::{FOUR_BYTE, TWO_BYTE};

pub(super) const ENCODING: usize = 58;

const LEAD: u32 = 0x81;
const DIGIT: u32 = 0x30;
const TWO_BYTE_TRAILS: u32 = 190;
const FOUR_BYTE_PAIR: u32 = 1260;

fn bytes(codepoint: u32) -> [u8; 4] {
    codepoint.to_be_bytes()
}

pub(super) fn packed_length(codepoint: u32) -> usize {
    if codepoint <= 0xff {
        1
    } else if codepoint <= 0xffff {
        2
    } else {
        4
    }
}

pub(super) fn next_char(input: &[u8], end: usize, index: &mut usize) -> (bool, usize) {
    let Some(remaining) = input.get(*index..end) else { return (false, 0) };
    if remaining.is_empty() {
        return (true, 0);
    }
    let length = crate::onigmo::character_length(crate::onigmo::gb18030(), remaining);
    let consumed = if length > 0 {
        length as usize
    } else if length == -1 {
        1
    } else {
        remaining.len()
    };
    *index = index.wrapping_add(consumed);
    (length > 0, consumed)
}

pub(super) fn prev_char(input: &[u8], index: &mut usize) -> (bool, usize) {
    if *index == 0 {
        return (true, 0);
    }
    let end = *index;
    let Some(prefix) = input.get(..end) else { return (false, 0) };
    let start = crate::onigmo::previous_character(crate::onigmo::gb18030(), prefix, end);
    let mut next = start;
    let (valid, length) = next_char(prefix, end, &mut next);
    *index = start;
    (valid && next == end, length)
}

pub(super) fn expected_byte_count(input: &[u8], index: usize) -> i32 {
    let Some(remaining) = input.get(index..) else { return 1 };
    match crate::onigmo::character_length(crate::onigmo::gb18030(), remaining) {
        -1 => 1,
        length if length < -1 => (remaining.len() as i32).wrapping_sub(length).wrapping_sub(1),
        length => length,
    }
}

pub(super) fn valid_codepoint(codepoint: i64) -> bool {
    let Ok(codepoint) = u32::try_from(codepoint) else { return false };
    let length = packed_length(codepoint);
    let packed = bytes(codepoint);
    packed
        .get(4usize.wrapping_sub(length)..)
        .is_some_and(|character| crate::onigmo::character_length(crate::onigmo::gb18030(), character) == length as i32)
}

pub(super) fn to_unicode(codepoint: i64) -> i64 {
    if (0..=0x7f).contains(&codepoint) {
        return codepoint;
    }
    if !valid_codepoint(codepoint) {
        return -1;
    }
    let [first, second, third, fourth] = bytes(codepoint as u32).map(u32::from);
    if codepoint <= 0xffff {
        let base = if fourth < 0x7f { 0x40 } else { 0x41 };
        let pointer = third.wrapping_sub(LEAD).wrapping_mul(TWO_BYTE_TRAILS).wrapping_add(fourth.wrapping_sub(base));
        return TWO_BYTE.get(pointer as usize).map_or(-1, |&value| i64::from(value));
    }
    let pointer = first
        .wrapping_sub(LEAD)
        .wrapping_mul(10)
        .wrapping_add(second.wrapping_sub(DIGIT))
        .wrapping_mul(FOUR_BYTE_PAIR)
        .wrapping_add(third.wrapping_sub(LEAD).wrapping_mul(10))
        .wrapping_add(fourth.wrapping_sub(DIGIT));
    let index = FOUR_BYTE.partition_point(|&(start, _, _)| start <= pointer);
    let Some(&(start, unicode, count)) = FOUR_BYTE.get(index.wrapping_sub(1)) else { return -1 };
    let offset = pointer.wrapping_sub(start);
    if offset < count {
        i64::from(unicode.wrapping_add(offset))
    } else {
        -1
    }
}

pub(super) fn from_unicode(codepoint: i64) -> i64 {
    if (0..=0x7f).contains(&codepoint) {
        return codepoint;
    }
    let Ok(codepoint) = u32::try_from(codepoint) else { return -1 };
    let index = FOUR_BYTE.partition_point(|&(_, unicode, _)| unicode <= codepoint);
    if let Some(&(pointer, unicode, count)) = FOUR_BYTE.get(index.wrapping_sub(1)) {
        let offset = codepoint.wrapping_sub(unicode);
        if offset < count {
            let pointer = pointer.wrapping_add(offset);
            let pair = pointer / FOUR_BYTE_PAIR;
            let rest = pointer % FOUR_BYTE_PAIR;
            return i64::from(u32::from_be_bytes([
                (pair / 10).wrapping_add(LEAD) as u8,
                (pair % 10).wrapping_add(DIGIT) as u8,
                (rest / 10).wrapping_add(LEAD) as u8,
                (rest % 10).wrapping_add(DIGIT) as u8,
            ]));
        }
    }
    let Ok(codepoint) = u16::try_from(codepoint) else { return -1 };
    let Some(pointer) = TWO_BYTE.iter().position(|&value| value == codepoint) else { return -1 };
    let pointer = pointer as u32;
    let lead = (pointer / TWO_BYTE_TRAILS).wrapping_add(LEAD);
    let trail = pointer % TWO_BYTE_TRAILS;
    i64::from((lead << 8) | trail.wrapping_add(if trail < 0x3f { 0x40 } else { 0x41 }))
}
