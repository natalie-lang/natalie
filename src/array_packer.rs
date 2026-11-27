// Array#pack and the directive parser it shares with String#unpack.

use crate::{
    array_object::ArrayHandle,
    byte_buffer::Bytes,
    float_object::float_operand,
    integer_methods::{integer_float, integer_ratio_to_float},
    rational_object::rational_parts,
    read_outcome, read_value_outcome, responds_to, send_without_arguments,
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};

#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Endianness {
    Native,
    Little,
    Big,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct PackToken {
    pub(crate) directive: i8,
    pub(crate) count: i32,
    pub(crate) star: bool,
    pub(crate) native_size: bool,
    pub(crate) unknown: bool,
    pub(crate) endianness: Endianness,
    // A modifier that only integer directives accept, or zero.
    pub(crate) misplaced_modifier: i8,
}

pub(crate) struct Directives {
    bytes: *const u8,
    length: usize,
    index: usize,
}

impl Directives {
    /// # Safety
    ///
    /// The buffer holds `length` readable bytes while the directives are read.
    pub(crate) unsafe fn new(bytes: *const u8, length: usize) -> Self {
        Self { bytes, length, index: 0 }
    }

    pub(crate) fn next_token(&mut self) -> Option<PackToken> {
        next_token(self)
    }

    fn at(&self, index: usize) -> i8 {
        if index >= self.length {
            return 0;
        }
        (unsafe { self.bytes.wrapping_add(index).read() }) as i8
    }

    fn next(&mut self) -> i8 {
        if self.index >= self.length {
            return 0;
        }
        self.index = self.index.wrapping_add(1);
        self.at(self.index)
    }

    // Skips whitespace and comments before the next directive.
    fn current(&mut self) -> i8 {
        let mut byte = self.at(self.index);
        while self.index < self.length && matches!(byte as u8, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r') {
            self.index = self.index.wrapping_add(1);
            byte = self.at(self.index);
        }
        if byte == b'#' as i8 {
            while byte != 0 && byte != b'\n' as i8 {
                self.index = self.index.wrapping_add(1);
                byte = self.at(self.index);
            }
            if byte == b'\n' as i8 {
                self.index = self.index.wrapping_add(1);
                byte = self.at(self.index);
            }
        }
        byte
    }
}

fn accepts_modifiers(directive: i8) -> bool {
    matches!(directive as u8, b'i' | b'I' | b'j' | b'J' | b'l' | b'L' | b'q' | b'Q' | b's' | b'S')
}

fn apply_modifier(token: &mut PackToken, modifier: i8) {
    if !accepts_modifiers(token.directive) {
        token.misplaced_modifier = modifier;
    }
}

fn apply_endianness(token: &mut PackToken, modifier: i8) -> bool {
    let endianness = match modifier as u8 {
        b'>' => Endianness::Big,
        b'<' => Endianness::Little,
        _ => return false,
    };
    apply_modifier(token, modifier);
    token.endianness = endianness;
    true
}

fn next_token(directives: &mut Directives) -> Option<PackToken> {
    let directive = directives.current();
    let mut token = PackToken {
        directive,
        count: -1,
        star: false,
        native_size: false,
        unknown: false,
        endianness: Endianness::Native,
        misplaced_modifier: 0,
    };
    if directive == 0 {
        if directives.index >= directives.length {
            return None;
        }
        // A null byte inside the directives is an unknown directive, so the
        // caller can raise its own ArgumentError.
        directives.index = directives.index.wrapping_add(1);
        token.unknown = true;
        return Some(token);
    }

    let mut modifier = directives.next();
    if apply_endianness(&mut token, modifier) {
        modifier = directives.next();
    }
    if modifier == b'_' as i8 || modifier == b'!' as i8 {
        apply_modifier(&mut token, modifier);
        token.native_size = true;
        modifier = directives.next();
    }
    if apply_endianness(&mut token, modifier) {
        modifier = directives.next();
    }
    if (modifier as u8).is_ascii_digit() {
        let mut count: i32 = 0;
        while (modifier as u8).is_ascii_digit() {
            count = count.wrapping_mul(10).wrapping_add((modifier as u8).wrapping_sub(b'0') as i32);
            modifier = directives.next();
        }
        token.count = count;
    }
    if modifier == b'*' as i8 {
        directives.next();
        token.star = true;
    }
    Some(token)
}


// ArgumentError for a directive pack or unpack doesn't know, quoting
// unprintable bytes the way MRI's rb_str_quote_unprintable does.
pub(crate) unsafe fn nat_rust_unknown_pack_directive(
    env: *mut c_void, directives: *mut c_void, directive: i8, unpack: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    fn hex(output: &mut crate::byte_buffer::Bytes, byte: u8) {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        output.push(DIGITS.get((byte >> 4) as usize).copied().unwrap_or(b'0'));
        output.push(DIGITS.get((byte & 15) as usize).copied().unwrap_or(b'0'));
    }
    let mut quoted = crate::byte_buffer::Bytes::new();
    let bytes = unsafe { crate::string_object::string_bytes_address(directives) };
    let length = unsafe { crate::string_object::string_length_at(directives) };
    let mut index = 0;
    while index < length {
        let byte = unsafe { bytes.add(index).read() };
        let escape: &[u8] = match byte {
            0 => b"\\0",
            7 => b"\\a",
            8 => b"\\b",
            9 => b"\\t",
            10 => b"\\n",
            11 => b"\\v",
            12 => b"\\f",
            13 => b"\\r",
            0x1b => b"\\e",
            0x7f => b"\\c?",
            _ => b"",
        };
        if !escape.is_empty() {
            quoted.extend(escape);
        } else if byte < 0x20 {
            quoted.extend(b"\\u00");
            hex(&mut quoted, byte);
        } else if byte >= 0x80 {
            quoted.extend(b"\\x");
            hex(&mut quoted, byte);
        } else {
            quoted.push(byte);
        }
        index = index.wrapping_add(1);
    }
    let byte = directive as u8;
    let mut name = crate::byte_buffer::Bytes::new();
    if (0x20..0x7f).contains(&byte) {
        name.push(byte);
    } else {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        name.extend(b"\\x");
        name.push(DIGITS.get((byte >> 4) as usize).copied().unwrap_or(b'0'));
        name.push(DIGITS.get((byte & 15) as usize).copied().unwrap_or(b'0'));
    }
    use crate::errors::{raise, Part};
    let outcome: RubyResult<u64> = raise(
        env, c"ArgumentError",
        &[
            Part::Text(if unpack { b"unknown unpack directive '" } else { b"unknown pack directive '" }),
            Part::Bytes(name.data, name.length),
            Part::Text(b"' in '"),
            Part::Bytes(quoted.data, quoted.length),
            Part::Text(b"'"),
        ],
        native_exception,
    );
    unsafe { crate::write_outcome(outcome, payload) }
}

extern "C" {
    fn nat_rust_bignum_words(value: Value, count: *mut usize, negative: *mut bool) -> *const u32;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
}

const NATIVE_LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
const POINTER_SIZE: usize = core::mem::size_of::<usize>();

pub(crate) fn pack_argument_error(env: *mut c_void, message: &[u8], native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe {
        pack_argument_error_status(env, message.as_ptr().cast(), message.len(), native_exception, &mut detail)
    };
    read_value_outcome(status, detail)
}

pub(crate) fn misplaced_modifier_error(env: *mut c_void, modifier: i8, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut message = *b"'?' allowed only after types sSiIlLqQjJ";
    if let Some(slot) = message.get_mut(1) {
        *slot = modifier as u8;
    }
    pack_argument_error(env, &message, native_exception)
}

// Keep these tags in sync with array_object.cpp.
#[repr(u8)]
#[allow(dead_code)] // The native bridge formats each error.
enum PackError {
    TooFewArguments,
    NilString,
    NotString,
    ShortPointerBuffer,
    UnicodeRange,
    NegativeCompression,
    OutsideString,
}

#[repr(u8)]
#[derive(Clone, Copy)]
#[allow(dead_code)] // The native bridge applies the encoding.
enum PackEncoding {
    Unchanged,
    Utf8,
    Ascii,
}

fn hex_nibble(byte: u8) -> u8 {
    let value = match byte {
        b'0'..=b'9' => byte.wrapping_sub(b'0'),
        b'A'..=b'Z' => byte.wrapping_sub(b'A').wrapping_add(10),
        b'a'..=b'z' => byte.wrapping_sub(b'a').wrapping_add(10),
        _ => byte,
    };
    value & 0x0F
}

fn uu_character(value: u8) -> u8 {
    let six = value & 0x3F;
    if six == 0 { b'`' } else { six.wrapping_add(32) }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_character(bits: u32) -> u8 {
    BASE64.get((bits & 0x3F) as usize).copied().unwrap_or(b'=')
}

fn upper_hex(value: u8) -> u8 {
    if value < 10 { b'0'.wrapping_add(value) } else { b'A'.wrapping_add(value).wrapping_sub(10) }
}

// Packs one string argument for a string directive, appending to `output`.
struct StringPacker<'a> {
    source: *const u8,
    length: usize,
    index: usize,
    output: &'a mut Bytes,
    start: usize,
}

impl StringPacker<'_> {
    fn at_end(&self) -> bool {
        self.index >= self.length
    }

    fn next(&mut self) -> u8 {
        let index = self.index;
        self.index = self.index.wrapping_add(1);
        if index >= self.length { 0 } else { unsafe { self.source.wrapping_add(index).read() } }
    }

    fn repeat(&mut self, token: &PackToken, mut step: impl FnMut(&mut Self)) {
        if token.star {
            while !self.at_end() {
                step(self);
            }
        } else if token.count != -1 {
            let mut remaining = token.count;
            while remaining > 0 {
                step(self);
                remaining = remaining.wrapping_sub(1);
            }
        } else {
            step(self);
        }
    }

    fn pack_byte(&mut self, padding: u8) {
        let byte = if self.at_end() { padding } else { self.next() };
        self.output.push(byte);
    }

    fn pack_bit(&mut self, most_significant_first: bool) {
        if self.at_end() {
            return;
        }
        let position = (self.index % 8) as u32;
        let bit = self.next() & 1;
        let previous = if position > 0 { self.output.pop() } else { 0 };
        let shift = if most_significant_first { 7u32.wrapping_sub(position) } else { position };
        let mask = if bit == 1 { 1u8.rotate_left(shift) } else { 0 };
        self.output.push(previous | mask);
    }

    fn pack_nibble(&mut self, high_first: bool) {
        let first = self.index % 2 == 0;
        let nibble = hex_nibble(self.next());
        let byte = match (first, high_first) {
            (true, true) => nibble << 4,
            (true, false) => nibble,
            (false, true) => nibble | self.output.pop(),
            (false, false) => nibble << 4 | self.output.pop(),
        };
        self.output.push(byte);
    }

    fn pack_quoted_printable(&mut self, token: &PackToken) {
        let limit = if token.star || token.count <= 1 { 72 } else { token.count as usize };
        let mut line: usize = 0;
        let mut index: usize = 0;
        while index < self.length {
            let byte = unsafe { self.source.wrapping_add(index).read() };
            if byte == b'\t' || byte == b'\n' || ((0x20..0x7F).contains(&byte) && byte != b'=') {
                self.output.push(byte);
                line = if byte == b'\n' { 0 } else { line.wrapping_add(1) };
            } else {
                self.output.extend(&[b'=', upper_hex(byte >> 4), upper_hex(byte & 0xF)]);
                line = line.wrapping_add(3);
            }
            let next = index.wrapping_add(1);
            let end_of_line = next >= self.length || unsafe { self.source.wrapping_add(next).read() } == b'\n';
            if (byte == b'\t' || byte == b' ') && end_of_line {
                self.output.extend(b"=\n");
                line = 0;
            }
            if line > limit {
                self.output.extend(b"=\n");
                line = 0;
            }
            index = next;
        }
        if line > 0 {
            self.output.extend(b"=\n");
        }
    }

    fn pack_base64(&mut self, token: &PackToken) {
        if self.length == 0 {
            return;
        }
        let count = if !token.star && (token.count == 0 || token.count >= 3) { token.count as usize } else { 45 };
        let per_line = (count / 3).wrapping_mul(4);
        let mut pushed: usize = 0;
        let mut emit = |output: &mut Bytes, byte: u8| {
            pushed = pushed.wrapping_add(1);
            output.push(byte);
            if pushed.checked_rem(per_line) == Some(0) {
                output.push(b'\n');
            }
        };
        while !self.at_end() {
            let available = self.length.wrapping_sub(self.index);
            let first = self.next() as u32;
            let second = self.next() as u32;
            let third = self.next() as u32;
            let bits = first << 16 | second << 8 | third;
            emit(self.output, base64_character(bits >> 18));
            emit(self.output, base64_character(bits >> 12));
            emit(self.output, if available >= 2 { base64_character(bits >> 6) } else { b'=' });
            emit(self.output, if available >= 3 { base64_character(bits) } else { b'=' });
        }
        if count > 0 && self.output.length > self.start && self.output.last() != Some(b'\n') {
            self.output.push(b'\n');
        }
    }

    fn pack_uuencoded(&mut self, token: &PackToken) {
        let fixed = !token.star && token.count > 2;
        let count = if fixed { let count = token.count as usize; count.wrapping_sub(count % 3) } else { 45 };
        while !self.at_end() {
            let first_index = self.index;
            let line_start = self.output.length;
            let consumed = |packer: &Self| packer.index.min(packer.length).wrapping_sub(first_index);
            while !self.at_end() && consumed(self) < count {
                let first = self.next();
                let second = self.next();
                let third = self.next();
                self.output.extend(&[
                    uu_character(first >> 2),
                    uu_character(first << 4 | second >> 4),
                    uu_character(second << 2 | third >> 6),
                    uu_character(third),
                ]);
            }
            let length = if fixed { consumed(self) } else { count.min(consumed(self)) };
            self.output.insert(line_start, uu_character(length as u8));
            self.output.push(b'\n');
        }
    }

    fn pack(&mut self, token: &PackToken, pointer: usize) {
        match token.directive as u8 {
            b'a' => self.repeat(token, |packer| packer.pack_byte(0)),
            b'A' => self.repeat(token, |packer| packer.pack_byte(b' ')),
            b'b' => self.repeat(token, |packer| packer.pack_bit(false)),
            b'B' => self.repeat(token, |packer| packer.pack_bit(true)),
            b'h' => self.repeat(token, |packer| packer.pack_nibble(false)),
            b'H' => self.repeat(token, |packer| packer.pack_nibble(true)),
            b'M' => self.pack_quoted_printable(token),
            b'm' => self.pack_base64(token),
            b'u' => self.pack_uuencoded(token),
            b'P' | b'p' => {
                let mut position = 0;
                while position < POINTER_SIZE {
                    let byte_index = if NATIVE_LITTLE_ENDIAN { position } else { POINTER_SIZE.wrapping_sub(1).wrapping_sub(position) };
                    self.output.push((pointer.rotate_right(byte_index.wrapping_mul(8) as u32) & 0xFF) as u8);
                    position = position.wrapping_add(1);
                }
            }
            _ => {
                if token.star {
                    while !self.at_end() {
                        self.pack_byte(0);
                    }
                    if self.output.length == self.start || self.output.last() != Some(0) {
                        self.output.push(0);
                    }
                } else {
                    self.repeat(token, |packer| packer.pack_byte(0));
                }
            }
        }
    }
}

// The low 64 bits of an Integer's two's complement representation.
fn low_bits(value: Value) -> u64 {
    if let Some(number) = value.as_fixnum() {
        return number as u64;
    }
    let mut count = 0;
    let mut negative = false;
    let words = unsafe { nat_rust_bignum_words(value, &mut count, &mut negative) };
    let word = |index: usize| if index < count { (unsafe { words.wrapping_add(index).read() }) as u64 } else { 0 };
    let magnitude = word(0) | word(1) << 32;
    if negative { magnitude.wrapping_neg() } else { magnitude }
}

fn is_negative(value: Value) -> bool {
    if let Some(number) = value.as_fixnum() {
        return number < 0;
    }
    let mut count = 0;
    let mut negative = false;
    unsafe { nat_rust_bignum_words(value, &mut count, &mut negative) };
    negative
}

fn push_word(output: &mut Bytes, word: u64, size: usize, little_endian: bool) {
    let mut position = 0;
    while position < size {
        let byte_index = if little_endian { position } else { size.wrapping_sub(1).wrapping_sub(position) };
        output.push((word.rotate_right(byte_index.wrapping_mul(8) as u32) & 0xFF) as u8);
        position = position.wrapping_add(1);
    }
}

// Appends the BER-compressed form of a nonnegative Integer.
fn push_ber(output: &mut Bytes, value: Value) {
    let start = output.length;
    let (words, count, single);
    if let Some(number) = value.as_fixnum() {
        single = [number as u32, (number as u64 >> 32) as u32];
        words = single.as_ptr();
        count = 2;
    } else {
        let mut length = 0;
        let mut negative = false;
        words = unsafe { nat_rust_bignum_words(value, &mut length, &mut negative) };
        count = length;
    }
    let total_bits = count.wrapping_mul(32);
    let mut bit: usize = 0;
    let mut first = true;
    loop {
        let mut group: u8 = 0;
        let mut offset = 0;
        while offset < 7 {
            let position = bit.wrapping_add(offset);
            if position < total_bits {
                let word = unsafe { words.wrapping_add(position / 32).read() };
                if word.rotate_right((position % 32) as u32) & 1 == 1 {
                    group |= 1u8.rotate_left(offset as u32);
                }
            }
            offset = offset.wrapping_add(1);
        }
        bit = bit.wrapping_add(7);
        output.push(if first { group } else { group | 0x80 });
        first = false;
        // Stop once no set bits remain above the groups written so far.
        let mut remaining = false;
        let mut position = bit;
        while position < total_bits {
            let word = unsafe { words.wrapping_add(position / 32).read() };
            if word.rotate_right((position % 32) as u32) & 1 == 1 {
                remaining = true;
                break;
            }
            position = position.wrapping_add(1);
        }
        if !remaining {
            break;
        }
    }
    output.reverse_from(start);
}

fn push_utf8(output: &mut Bytes, codepoint: u32) {
    if codepoint < 0x80 {
        output.push(codepoint as u8);
    } else if codepoint < 0x800 {
        output.extend(&[0xC0 | (codepoint >> 6 & 0x1F) as u8, 0x80 | (codepoint & 0x3F) as u8]);
    } else if codepoint < 0x10000 {
        output.extend(&[
            0xE0 | (codepoint >> 12 & 0x0F) as u8,
            0x80 | (codepoint >> 6 & 0x3F) as u8,
            0x80 | (codepoint & 0x3F) as u8,
        ]);
    } else {
        output.extend(&[
            0xF0 | (codepoint >> 18 & 0x07) as u8,
            0x80 | (codepoint >> 12 & 0x3F) as u8,
            0x80 | (codepoint >> 6 & 0x3F) as u8,
            0x80 | (codepoint & 0x3F) as u8,
        ]);
    }
}

struct Packer {
    env: *mut c_void,
    source: Value,
    index: usize,
    output: Bytes,
    encoding: PackEncoding,
    associates: Value,
    native_exception: *mut c_void,
}

impl Packer {
    fn error(&self, error: PackError, value: Value, detail: i64) -> RubyResult<Value> {
        let mut result = 0;
        let status = unsafe { pack_error(self.env, error, value, detail, self.native_exception, &mut result) };
        read_value_outcome(status, result)
    }

    fn length(&self) -> usize {
        ArrayHandle::from_value(self.source).map_or(0, |array| array.len())
    }

    fn at_end(&self) -> bool {
        self.index >= self.length()
    }

    fn item(&self) -> Value {
        ArrayHandle::from_value(self.source).and_then(|array| array.get(self.index)).unwrap_or(Value::NIL)
    }

    // Runs `pack` once per element the token consumes.
    fn each_item(&mut self, token: &PackToken, mut pack: impl FnMut(&mut Self, Value) -> RubyResult<()>) -> RubyResult<()> {
        let start = self.index;
        let count = if token.count != -1 { token.count as usize } else { 1 };
        loop {
            if token.star {
                if self.at_end() {
                    return Ok(());
                }
            } else {
                if self.index.wrapping_sub(start) >= count {
                    return Ok(());
                }
                if self.at_end() {
                    self.error(PackError::TooFewArguments, Value::NIL, 0)?;
                }
            }
            let item = self.item();
            pack(self, item)?;
            self.index = self.index.wrapping_add(1);
        }
    }

    fn string_argument(&self, directive: u8, item: Value) -> RubyResult<Option<Value>> {
        if item.is_nil() {
            if directive == b'u' || directive == b'm' {
                self.error(PackError::NilString, item, 0)?;
            }
            return Ok(None);
        }
        if responds_to(self.env, item, c"to_str", self.native_exception)? {
            return coerce_value(self.env, item, ValueConversion::String, self.native_exception).map(Some);
        }
        if directive == b'M' && responds_to(self.env, item, c"to_s", self.native_exception)? {
            let converted = send_without_arguments(self.env, item, c"to_s", self.native_exception)?;
            if unsafe { crate::object::is_string(converted) } {
                return Ok(Some(converted));
            }
            return coerce_value(self.env, converted, ValueConversion::Stringify, self.native_exception).map(Some);
        }
        self.error(PackError::NotString, item, 0).map(Some)
    }

    fn pack_string(&mut self, token: &PackToken) -> RubyResult<()> {
        let directive = token.directive as u8;
        if self.at_end() {
            self.error(PackError::TooFewArguments, Value::NIL, 0)?;
        }
        let item = self.item();
        let string = self.string_argument(directive, item)?;
        let (bytes, length) = match string {
            Some(string) => {
                let pointer = string.to_bits() as *mut c_void;
                unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
            }
            None => (b"".as_ptr(), 0),
        };
        if directive == b'P' && string.is_some() && token.count >= 0 && token.count as usize > length {
            self.error(PackError::ShortPointerBuffer, Value::from_fixnum(length as i64), token.count as i64)?;
        }
        let start = self.output.length;
        StringPacker { source: bytes, length, index: 0, output: &mut self.output, start }
            .pack(token, if string.is_some() { bytes as usize } else { 0 });
        if directive == b'p' || directive == b'P' {
            if self.associates.is_nil() {
                self.associates = ArrayHandle::create(1, self.native_exception)?.1;
            }
            let mut detail = 0;
            let status = unsafe { nat_rust_collect_array_element(self.associates, item, self.native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        if matches!(directive, b'm' | b'M' | b'u') {
            self.encoding = PackEncoding::Ascii;
        }
        self.index = self.index.wrapping_add(1);
        Ok(())
    }

    fn pack_integers(&mut self, token: &PackToken) -> RubyResult<()> {
        let directive = token.directive as u8;
        let little = token.endianness == Endianness::Little
            || (token.endianness == Endianness::Native && NATIVE_LITTLE_ENDIAN);
        let long_size = if token.native_size { core::mem::size_of::<core::ffi::c_long>() } else { 4 };
        let (size, little) = match directive {
            b'C' | b'c' => (1, little),
            b'I' | b'i' => (4, little),
            b'J' | b'j' => (POINTER_SIZE, little),
            b'L' | b'l' => (long_size, little),
            b'N' => (4, false),
            b'n' => (2, false),
            b'Q' | b'q' => (8, little),
            b'S' | b's' => (2, little),
            b'V' => (4, true),
            b'v' => (2, true),
            _ => (0, little),
        };
        self.each_item(token, |packer, item| {
            let integer = coerce_value(packer.env, item, ValueConversion::Integer, packer.native_exception)?;
            match directive {
                b'U' => {
                    let number = integer.as_fixnum();
                    match number {
                        Some(number) if (0..=0xFFFF_FFFF).contains(&number) => push_utf8(&mut packer.output, number as u32),
                        _ => {
                            packer.error(PackError::UnicodeRange, integer, 0)?;
                        }
                    }
                }
                b'w' => {
                    if is_negative(integer) {
                        packer.error(PackError::NegativeCompression, integer, 0)?;
                    }
                    push_ber(&mut packer.output, integer);
                }
                _ => push_word(&mut packer.output, low_bits(integer), size, little),
            }
            Ok(())
        })?;
        if directive == b'U' {
            self.encoding = PackEncoding::Utf8;
        }
        Ok(())
    }

    fn pack_floats(&mut self, token: &PackToken) -> RubyResult<()> {
        let (size, little) = match token.directive as u8 {
            b'D' | b'd' => (8, NATIVE_LITTLE_ENDIAN),
            b'E' => (8, true),
            b'e' => (4, true),
            b'F' | b'f' => (4, NATIVE_LITTLE_ENDIAN),
            b'G' => (8, false),
            _ => (4, false),
        };
        self.each_item(token, |packer, item| {
            let number = if let Some(number) = integer_float(item) {
                number
            } else if let Some((numerator, denominator)) = rational_parts(item) {
                integer_ratio_to_float(packer.env, numerator, denominator, 0, packer.native_exception)?
            } else if let Some(number) = float_operand(item) {
                number
            } else {
                conversion_error(packer.env, item, c"Float", ConversionError::Missing, packer.native_exception)?;
                0.0
            };
            let word = if size == 4 { (number as f32).to_bits() as u64 } else { number.to_bits() };
            push_word(&mut packer.output, word, size, little);
            Ok(())
        })
    }

    fn pack_token(&mut self, directives: *mut c_void, token: &PackToken) -> RubyResult<()> {
        if token.misplaced_modifier != 0 {
            misplaced_modifier_error(self.env, token.misplaced_modifier, self.native_exception)?;
        }
        let count = if token.count < 0 { 1 } else { token.count as usize };
        match if token.unknown { 0 } else { token.directive as u8 } {
            b'A' | b'a' | b'B' | b'b' | b'H' | b'h' | b'M' | b'm' | b'P' | b'p' | b'u' | b'Z' => self.pack_string(token),
            b'C' | b'c' | b'I' | b'i' | b'J' | b'j' | b'L' | b'l' | b'N' | b'n' | b'Q' | b'q' | b'S' | b's' | b'U'
            | b'V' | b'v' | b'w' => self.pack_integers(token),
            b'D' | b'd' | b'E' | b'e' | b'F' | b'f' | b'G' | b'g' => self.pack_floats(token),
            b'x' => {
                if !token.star {
                    let mut remaining = count;
                    while remaining > 0 {
                        self.output.push(0);
                        remaining = remaining.wrapping_sub(1);
                    }
                }
                Ok(())
            }
            b'X' => {
                if !token.star {
                    if self.output.length == 0 || self.output.length < count {
                        self.error(PackError::OutsideString, Value::NIL, 0)?;
                    }
                    self.output.truncate(self.output.length.wrapping_sub(count));
                }
                Ok(())
            }
            b'@' => {
                while self.output.length < count {
                    self.output.push(0);
                }
                self.output.truncate(count);
                Ok(())
            }
            _ => {
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_unknown_pack_directive(self.env, directives, token.directive, false, self.native_exception, &mut detail)
                };
                read_outcome(status, detail).map(|_| ())
            }
        }
    }
}

/// # Safety
///
/// The environment, source array, directives string, and buffer string stay
/// live across Ruby conversions. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_pack(
    env: *mut c_void, source: Value, directives: *mut c_void, buffer: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut packer = Packer {
            env,
            source,
            index: 0,
            output: Bytes::new(),
            encoding: PackEncoding::Unchanged,
            associates: Value::NIL,
            native_exception,
        };
        let (existing, existing_length) = unsafe { (crate::string_object::string_bytes_address(buffer), crate::string_object::string_length_at(buffer)) };
        let mut offset = 0;
        while offset < existing_length {
            packer.output.push(unsafe { existing.wrapping_add(offset).read() });
            offset = offset.wrapping_add(1);
        }
        let mut parser = unsafe { Directives::new(crate::string_object::string_bytes_address(directives), crate::string_object::string_length_at(directives)) };
        while let Some(token) = parser.next_token() {
            packer.pack_token(directives, &token)?;
        }
        if packer.output.failed {
            return pack_argument_error(env, b"failed to allocate memory", native_exception);
        }
        crate::string_object::set_bytes(buffer, packer.output.data, packer.output.length, native_exception)?;
        match packer.encoding {
            PackEncoding::Utf8 => crate::string_object::set_encoding(buffer, crate::string_object::utf8_encoding()),
            PackEncoding::Ascii => crate::string_object::set_encoding(buffer, unsafe { crate::string_object::nat_rust_ascii_encoding() }),
            PackEncoding::Unchanged => {}
        }
        crate::string_object::set_associated(buffer, packer.associates);
        Ok(Value::from_bits(buffer as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

crate::rust_method::rust_method!(nat_rust_array_pack_method, |env, array, args, keywords, _, ne| {
    use crate::string_object::{nat_rust_ascii_encoding, nat_rust_binary_encoding, string_from_bytes};
    let mut directives = args.get(0);
    if !unsafe { crate::object::is_string(directives) } {
        directives = crate::value::coerce_value(env, directives, crate::value::ValueConversion::String, ne)?;
    }
    if unsafe { crate::string_object::string_length_at(directives.to_bits() as *mut c_void) } == 0 {
        return string_from_bytes(b"".as_ptr(), 0, unsafe { nat_rust_ascii_encoding() }, ne);
    }
    let buffer = match keywords.get(0) {
        Some(buffer) => {
            if !unsafe { crate::object::is_string(buffer) } {
                let message = crate::format_start(c"buffer must be String, not ", ne)?;
                let class = crate::send_with_arguments(env, buffer, c"class", &[], ne)?;
                let name = crate::send_with_arguments(env, class, c"inspect", &[], ne)?;
                crate::send_with_arguments(env, message, c"<<", &[name], ne)?;
                let error = crate::top_level_constant(env, c"TypeError", ne)?;
                let exception = crate::send_with_arguments(env, error, c"new", &[message], ne)?;
                return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
            }
            crate::assert_not_frozen(env, buffer, ne)?;
            buffer
        }
        None => string_from_bytes(b"".as_ptr(), 0, unsafe { nat_rust_binary_encoding() }, ne)?,
    };
    let mut detail = 0;
    let status = unsafe { nat_rust_array_pack(env, array, directives.to_bits() as *mut c_void, buffer.to_bits() as *mut c_void, ne, &mut detail) };
    crate::read_value_outcome(status, detail)
});

unsafe fn pack_error(env: *mut c_void, error: PackError, value: Value, detail: i64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = match error {
        PackError::TooFewArguments => raise(env, c"ArgumentError", &[Part::Text(b"too few arguments")], native_exception),
        PackError::NilString => raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of nil into String")], native_exception),
        PackError::NotString => {
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::ClassOf(value), Part::Text(b" into String")], native_exception)
        }
        PackError::ShortPointerBuffer => {
            let parts = [Part::Text(b"too short buffer for P("), Part::Display(value), Part::Text(b" for "), Part::Integer(detail), Part::Text(b")")];
            raise(env, c"ArgumentError", &parts, native_exception)
        }
        PackError::UnicodeRange => raise(env, c"RangeError", &[Part::Text(b"pack(U): value out of range")], native_exception),
        PackError::NegativeCompression => raise(env, c"ArgumentError", &[Part::Text(b"can't compress negative numbers")], native_exception),
        PackError::OutsideString => raise(env, c"ArgumentError", &[Part::Text(b"X outside of string")], native_exception),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn pack_argument_error_status(env: *mut c_void, message: *const c_char, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"ArgumentError", &[Part::Bytes(message.cast(), length)], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}
