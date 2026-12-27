//! Onigmo's encoding tables, called directly from Rust. `OnigEncodingType`
//! mirrors `OnigEncodingTypeST` in ext/onigmo/onigmo.h.

use core::ffi::{c_char, c_int, c_uint, c_void};

type CodePoint = c_uint;

#[repr(C)]
pub(crate) struct OnigEncodingType {
    precise_mbc_enc_len: unsafe extern "C" fn(*const u8, *const u8, Onig) -> c_int,
    name: *const c_char,
    max_enc_len: c_int,
    min_enc_len: c_int,
    is_mbc_newline: *const c_void,
    mbc_to_code: unsafe extern "C" fn(*const u8, *const u8, Onig) -> CodePoint,
    code_to_mbclen: unsafe extern "C" fn(CodePoint, Onig) -> c_int,
    code_to_mbc: unsafe extern "C" fn(CodePoint, *mut u8, Onig) -> c_int,
    mbc_case_fold: *const c_void,
    apply_all_case_fold: *const c_void,
    get_case_fold_codes_by_str: *const c_void,
    property_name_to_ctype: *const c_void,
    is_code_ctype: unsafe extern "C" fn(CodePoint, c_uint, Onig) -> c_int,
    get_ctype_code_range: *const c_void,
    left_adjust_char_head: unsafe extern "C" fn(*const u8, *const u8, *const u8, Onig) -> *const u8,
    is_allowed_reverse_match: *const c_void,
    case_map: unsafe extern "C" fn(*mut c_uint, *mut *const u8, *const u8, *mut u8, *mut u8, Onig) -> c_int,
    ruby_encoding_index: c_int,
    flags: c_uint,
}

pub(crate) type Onig = *const OnigEncodingType;

extern "C" {
    static OnigEncodingASCII: OnigEncodingType;
    static OnigEncodingISO_8859_1: OnigEncodingType;
    static OnigEncodingISO_8859_2: OnigEncodingType;
    static OnigEncodingISO_8859_3: OnigEncodingType;
    static OnigEncodingISO_8859_4: OnigEncodingType;
    static OnigEncodingISO_8859_5: OnigEncodingType;
    static OnigEncodingISO_8859_6: OnigEncodingType;
    static OnigEncodingISO_8859_7: OnigEncodingType;
    static OnigEncodingISO_8859_8: OnigEncodingType;
    static OnigEncodingISO_8859_9: OnigEncodingType;
    static OnigEncodingISO_8859_10: OnigEncodingType;
    static OnigEncodingISO_8859_11: OnigEncodingType;
    static OnigEncodingISO_8859_13: OnigEncodingType;
    static OnigEncodingISO_8859_14: OnigEncodingType;
    static OnigEncodingISO_8859_15: OnigEncodingType;
    static OnigEncodingISO_8859_16: OnigEncodingType;
    static OnigEncodingUTF_8: OnigEncodingType;
    static OnigEncodingUTF_16BE: OnigEncodingType;
    static OnigEncodingUTF_16LE: OnigEncodingType;
    static OnigEncodingUTF_32BE: OnigEncodingType;
    static OnigEncodingUTF_32LE: OnigEncodingType;
    static OnigEncodingEUC_KR: OnigEncodingType;
    static OnigEncodingEUC_JP: OnigEncodingType;
    static OnigEncodingShift_JIS: OnigEncodingType;
    static OnigEncodingKOI8_R: OnigEncodingType;
    static OnigEncodingKOI8_U: OnigEncodingType;
    static OnigEncodingWindows_1250: OnigEncodingType;
    static OnigEncodingWindows_1251: OnigEncodingType;
    static OnigEncodingWindows_1252: OnigEncodingType;
    static OnigEncodingWindows_1253: OnigEncodingType;
    static OnigEncodingWindows_1254: OnigEncodingType;
    static OnigEncodingWindows_1257: OnigEncodingType;
    static OnigEncodingBIG5: OnigEncodingType;
    static OnigEncodingGB18030: OnigEncodingType;
    fn onigenc_get_prev_char_head(encoding: Onig, start: *const u8, s: *const u8, end: *const u8) -> *const u8;
}

const CTYPE_ALPHA: c_uint = 1;
const CTYPE_DIGIT: c_uint = 4;
const CTYPE_PRINT: c_uint = 7;

pub(crate) const CASE_UPCASE: c_uint = 1 << 13;
pub(crate) const CASE_DOWNCASE: c_uint = 1 << 14;
pub(crate) const CASE_TITLECASE: c_uint = 1 << 15;
pub(crate) const CASE_FOLD: c_uint = 1 << 19;
pub(crate) const CASE_FOLD_TURKISH_AZERI: c_uint = 1 << 20;
pub(crate) const CASE_FOLD_LITHUANIAN: c_uint = 1 << 21;
pub(crate) const CASE_ASCII_ONLY: c_uint = 1 << 22;

pub(crate) const CODE_TO_MBC_MAXLEN: usize = 7;

// Natalie encoding numbers (encodings.hpp) and the Onigmo encoding each uses.
// Encodings missing here use ASCII.
fn table() -> [(usize, Onig); 33] {
    [
        (2, &raw const OnigEncodingASCII),
        (27, &raw const OnigEncodingISO_8859_1),
        (28, &raw const OnigEncodingISO_8859_2),
        (29, &raw const OnigEncodingISO_8859_3),
        (30, &raw const OnigEncodingISO_8859_4),
        (31, &raw const OnigEncodingISO_8859_5),
        (32, &raw const OnigEncodingISO_8859_6),
        (33, &raw const OnigEncodingISO_8859_7),
        (34, &raw const OnigEncodingISO_8859_8),
        (35, &raw const OnigEncodingISO_8859_9),
        (36, &raw const OnigEncodingISO_8859_10),
        (37, &raw const OnigEncodingISO_8859_11),
        (38, &raw const OnigEncodingISO_8859_13),
        (39, &raw const OnigEncodingISO_8859_14),
        (40, &raw const OnigEncodingISO_8859_15),
        (41, &raw const OnigEncodingISO_8859_16),
        (3, &raw const OnigEncodingUTF_8),
        (7, &raw const OnigEncodingUTF_16BE),
        (6, &raw const OnigEncodingUTF_16LE),
        (5, &raw const OnigEncodingUTF_32BE),
        (4, &raw const OnigEncodingUTF_32LE),
        (crate::encoding::EUC_JP, &raw const OnigEncodingEUC_JP),
        (crate::encoding::EUC_KR, &raw const OnigEncodingEUC_KR),
        (crate::encoding::SHIFT_JIS, &raw const OnigEncodingShift_JIS),
        (42, &raw const OnigEncodingKOI8_R),
        (43, &raw const OnigEncodingKOI8_U),
        (44, &raw const OnigEncodingWindows_1250),
        (45, &raw const OnigEncodingWindows_1251),
        (46, &raw const OnigEncodingWindows_1252),
        (47, &raw const OnigEncodingWindows_1253),
        (48, &raw const OnigEncodingWindows_1254),
        (51, &raw const OnigEncodingWindows_1257),
        (crate::encoding::GB18030, gb18030()),
    ]
}

pub(crate) fn ascii() -> Onig {
    &raw const OnigEncodingASCII
}

pub(crate) fn big5() -> Onig {
    &raw const OnigEncodingBIG5
}

pub(crate) fn gb18030() -> Onig {
    &raw const OnigEncodingGB18030
}

/// The Onigmo encoding for a Natalie encoding number.
pub(crate) fn onig_encoding(number: usize) -> Onig {
    let table = table();
    let mut index = 0;
    while let Some(&(candidate, encoding)) = table.get(index) {
        if candidate == number {
            return encoding;
        }
        index = index.wrapping_add(1);
    }
    ascii()
}

/// The Onigmo encoding a Natalie Encoding object uses.
pub(crate) fn nat_rust_onig_encoding(encoding: *const c_void) -> Onig {
    onig_encoding(crate::string_object::encoding_number(encoding))
}

/// The Encoding object for an Onigmo encoding; US-ASCII when Natalie has none.
pub(crate) fn nat_rust_onig_to_ruby_encoding(encoding: Onig) -> *mut c_void {
    let table = table();
    let mut index = 0;
    let mut number = 2;
    while let Some(&(candidate, onig)) = table.get(index) {
        if onig == encoding {
            number = candidate;
            break;
        }
        index = index.wrapping_add(1);
    }
    crate::encoding::nat_rust_encoding_object(number)
}

pub(crate) fn min_length(encoding: Onig) -> usize {
    unsafe { (*encoding).min_enc_len as usize }
}

pub(crate) fn max_length(encoding: Onig) -> c_int {
    unsafe { (*encoding).max_enc_len }
}

/// # Safety
///
/// Start, position, and end must describe the same live byte buffer.
pub(crate) unsafe fn left_char_head(encoding: Onig, start: *const u8, position: *const u8, end: *const u8) -> *const u8 {
    unsafe { ((*encoding).left_adjust_char_head)(start, position, end, encoding) }
}

/// The length of the character at the start of `bytes`: positive when it is
/// complete, otherwise Onigmo's negative invalid or need-more code.
pub(crate) fn character_length(encoding: Onig, bytes: &[u8]) -> c_int {
    if bytes.is_empty() {
        // ONIGENC_CONSTRUCT_MBCLEN_NEEDMORE(1)
        return -2;
    }
    let range = bytes.as_ptr_range();
    unsafe { ((*encoding).precise_mbc_enc_len)(range.start, range.end, encoding) }
}

/// The codepoint of the character at the start of `bytes`, or 0 when
/// `bytes` doesn't start with a complete character.
pub(crate) fn to_codepoint(encoding: Onig, bytes: &[u8]) -> u32 {
    let length = character_length(encoding, bytes);
    if length <= 0 || length as usize > bytes.len() {
        return 0;
    }
    let range = bytes.as_ptr_range();
    unsafe { ((*encoding).mbc_to_code)(range.start, range.end, encoding) }
}

pub(crate) fn codepoint_length(encoding: Onig, codepoint: u32) -> c_int {
    unsafe { ((*encoding).code_to_mbclen)(codepoint, encoding) }
}

/// Writes `codepoint` to the start of `output` and returns its length. When
/// it has no encoding or doesn't fit, nothing is written and the result is
/// the length it needs (or Onigmo's error).
pub(crate) fn write_codepoint(encoding: Onig, codepoint: u32, output: &mut [u8]) -> c_int {
    let length = codepoint_length(encoding, codepoint);
    if length <= 0 || length as usize > output.len() {
        return length;
    }
    unsafe { ((*encoding).code_to_mbc)(codepoint, output.as_mut_ptr(), encoding) }
}

fn is_ctype(encoding: Onig, codepoint: u32, ctype: c_uint) -> bool {
    unsafe { ((*encoding).is_code_ctype)(codepoint, ctype, encoding) != 0 }
}

pub(crate) fn is_alpha(encoding: Onig, codepoint: u32) -> bool {
    is_ctype(encoding, codepoint, CTYPE_ALPHA)
}

pub(crate) fn is_digit(encoding: Onig, codepoint: u32) -> bool {
    is_ctype(encoding, codepoint, CTYPE_DIGIT)
}

pub(crate) fn is_print(encoding: Onig, codepoint: u32) -> bool {
    is_ctype(encoding, codepoint, CTYPE_PRINT)
}

/// The start of the character before `offset` in `bytes`.
pub(crate) fn previous_character(encoding: Onig, bytes: &[u8], offset: usize) -> usize {
    let offset = offset.min(bytes.len());
    let range = bytes.as_ptr_range();
    let previous = unsafe { onigenc_get_prev_char_head(encoding, range.start, range.start.wrapping_add(offset), range.end) };
    if previous.is_null() {
        offset.wrapping_sub(1)
    } else {
        (previous as usize).wrapping_sub(range.start as usize)
    }
}

/// Maps the character at `*bytes` with Onigmo's case_map, advancing past it.
/// Returns the bytes written or a negative error.
///
/// # Safety
///
/// `encoding` points to a valid Onigmo encoding, `*bytes..end` is a readable
/// byte range, and `out..out_end` is a writable byte range.
pub(crate) unsafe fn case_map(
    encoding: Onig,
    flags: &mut c_uint,
    bytes: &mut *const u8,
    end: *const u8,
    out: *mut u8,
    out_end: *mut u8,
) -> c_int {
    unsafe { ((*encoding).case_map)(flags, bytes, end, out, out_end, encoding) }
}
