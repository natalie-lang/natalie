// Array#pack and the directive parser it shares with String#unpack.

use crate::object::Gc;
use crate::{
    byte_buffer::{ByteResult, Bytes},
    float_object::float_operand,
    integer_methods::{integer_float, integer_ratio_to_float},
    rational_object::rational_parts,
    responds_to, send_without_arguments,
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    ArrayObject, RubyResult, Value,
};
use core::ffi::c_void;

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

pub(crate) struct Directives<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl<'a> Directives<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, index: 0 }
    }

    pub(crate) fn next_token(&mut self) -> Option<PackToken> {
        next_token(self)
    }

    fn at(&self, index: usize) -> i8 {
        self.bytes.get(index).copied().unwrap_or(0) as i8
    }

    fn next(&mut self) -> i8 {
        if self.index >= self.bytes.len() {
            return 0;
        }
        self.index = self.index.wrapping_add(1);
        self.at(self.index)
    }

    // Skips whitespace and comments before the next directive.
    fn current(&mut self) -> i8 {
        let mut byte = self.at(self.index);
        while self.index < self.bytes.len() && matches!(byte as u8, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r') {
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

fn next_token(directives: &mut Directives<'_>) -> Option<PackToken> {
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
        if directives.index >= directives.bytes.len() {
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
    if modifier == b'!' as i8 && matches!(directive as u8, b'x' | b'@') {
        token.native_size = true;
        modifier = directives.next();
        if !(modifier as u8).is_ascii_digit() {
            token.count = match modifier as u8 {
                b'c' | b'C' => 1,
                b's' | b'S' | b'n' | b'v' => 2,
                b'i' | b'I' | b'l' | b'L' | b'f' | b'F' | b'N' | b'V' | b'e' | b'g' => 4,
                b'q' | b'Q' | b'd' | b'D' | b'E' | b'G' => 8,
                b'j' | b'J' => POINTER_SIZE as i32,
                _ => -1,
            };
            directives.next();
            return Some(token);
        }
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

impl PackToken {
    pub(crate) fn padding(&self, env: crate::env::EnvRef, position: usize, start: usize) -> RubyResult<usize> {
        if self.count <= 0 {
            let message = if self.count == 0 { c"invalid alignment" } else { c"missing alignment" };
            return crate::integer_methods::integer_error(env, c"ArgumentError", message);
        }
        let offset = if self.directive as u8 == b'x' { position.wrapping_sub(start) } else { position };
        let alignment = self.count as usize;
        let rest = offset.checked_rem(alignment).unwrap_or(0);
        Ok(if rest == 0 { 0 } else { alignment.wrapping_sub(rest) })
    }
}

/// ArgumentError for a directive pack or unpack doesn't know, quoting
/// unprintable bytes the way MRI's rb_str_quote_unprintable does.
pub(crate) fn unknown_pack_directive(env: crate::env::EnvRef, directives: Value, directive: i8, unpack: bool) -> RubyResult<()> {
    fn hex(output: &mut Bytes, byte: u8) -> ByteResult<()> {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        output.push(DIGITS.get((byte >> 4) as usize).copied().unwrap_or(b'0'))?;
        output.push(DIGITS.get((byte & 15) as usize).copied().unwrap_or(b'0'))?;
        Ok(())
    }
    let mut quoted = crate::byte_buffer::Bytes::new();
    let directives_copy = crate::string_object::string_to_vec(directives.to_bits() as *mut c_void);
    for byte in directives_copy {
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
            quoted.extend(escape)?;
        } else if byte < 0x20 {
            quoted.extend(b"\\u00")?;
            hex(&mut quoted, byte)?;
        } else if byte >= 0x80 {
            quoted.extend(b"\\x")?;
            hex(&mut quoted, byte)?;
        } else {
            quoted.push(byte)?;
        }
    }
    let byte = directive as u8;
    let mut name = crate::byte_buffer::Bytes::new();
    if (0x20..0x7f).contains(&byte) {
        name.push(byte)?;
    } else {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        name.extend(b"\\x")?;
        name.push(DIGITS.get((byte >> 4) as usize).copied().unwrap_or(b'0'))?;
        name.push(DIGITS.get((byte & 15) as usize).copied().unwrap_or(b'0'))?;
    }
    use crate::errors::{raise, Part};
    raise(
        env,
        c"ArgumentError",
        &[
            Part::Text(if unpack { b"unknown unpack directive '" } else { b"unknown pack directive '" }),
            Part::Text(&name),
            Part::Text(b"' in '"),
            Part::Text(&quoted),
            Part::Text(b"'"),
        ],
    )
}

const NATIVE_LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
const POINTER_SIZE: usize = core::mem::size_of::<usize>();

pub(crate) fn pack_argument_error(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<Value> {
    crate::array_packer::argument_error_bytes(env, &message)
}

pub(crate) fn misplaced_modifier_error(env: crate::env::EnvRef, modifier: i8) -> RubyResult<Value> {
    let mut message = *b"'?' allowed only after types sSiIlLqQjJ";
    if let Some(slot) = message.get_mut(1) {
        *slot = modifier as u8;
    }
    pack_argument_error(env, &message)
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
    if six == 0 {
        b'`'
    } else {
        six.wrapping_add(32)
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_character(bits: u32) -> u8 {
    BASE64.get((bits & 0x3F) as usize).copied().unwrap_or(b'=')
}

fn upper_hex(value: u8) -> u8 {
    if value < 10 {
        b'0'.wrapping_add(value)
    } else {
        b'A'.wrapping_add(value).wrapping_sub(10)
    }
}

// Packs one string argument for a string directive, appending to `output`.
struct StringPacker<'a> {
    source: &'a [u8],
    index: usize,
    output: &'a mut Bytes,
    start: usize,
}

impl StringPacker<'_> {
    fn at_end(&self) -> bool {
        self.index >= self.source.len()
    }

    fn next(&mut self) -> u8 {
        let index = self.index;
        self.index = self.index.wrapping_add(1);
        self.source.get(index).copied().unwrap_or(0)
    }

    fn repeat(&mut self, token: &PackToken, mut step: impl FnMut(&mut Self) -> ByteResult<()>) -> ByteResult<()> {
        if token.star {
            while !self.at_end() {
                step(self)?;
            }
        } else if token.count != -1 {
            let mut remaining = token.count;
            while remaining > 0 {
                step(self)?;
                remaining = remaining.wrapping_sub(1);
            }
        } else {
            step(self)?;
        }
        Ok(())
    }

    fn pack_byte(&mut self, padding: u8) -> ByteResult<()> {
        let byte = if self.at_end() { padding } else { self.next() };
        self.output.push(byte)?;
        Ok(())
    }

    fn pack_bit(&mut self, most_significant_first: bool) -> ByteResult<()> {
        if self.at_end() {
            return Ok(());
        }
        let position = (self.index % 8) as u32;
        let bit = self.next() & 1;
        let previous = if position > 0 { self.output.pop() } else { 0 };
        let shift = if most_significant_first { 7u32.wrapping_sub(position) } else { position };
        let mask = if bit == 1 { 1u8.rotate_left(shift) } else { 0 };
        self.output.push(previous | mask)?;
        Ok(())
    }

    fn pack_nibble(&mut self, high_first: bool) -> ByteResult<()> {
        let first = self.index % 2 == 0;
        let nibble = hex_nibble(self.next());
        let byte = match (first, high_first) {
            (true, true) => nibble << 4,
            (true, false) => nibble,
            (false, true) => nibble | self.output.pop(),
            (false, false) => nibble << 4 | self.output.pop(),
        };
        self.output.push(byte)?;
        Ok(())
    }

    fn pack_quoted_printable(&mut self, token: &PackToken) -> ByteResult<()> {
        let limit = if token.star || token.count <= 1 { 72 } else { token.count as usize };
        let mut line: usize = 0;
        for (index, &byte) in self.source.iter().enumerate() {
            if byte == b'\t' || byte == b'\n' || ((0x20..0x7F).contains(&byte) && byte != b'=') {
                self.output.push(byte)?;
                line = if byte == b'\n' { 0 } else { line.wrapping_add(1) };
            } else {
                self.output.extend(&[b'=', upper_hex(byte >> 4), upper_hex(byte & 0xF)])?;
                line = line.wrapping_add(3);
            }
            let next = index.wrapping_add(1);
            let end_of_line = matches!(self.source.get(next), None | Some(b'\n'));
            if (byte == b'\t' || byte == b' ') && end_of_line {
                self.output.extend(b"=\n")?;
                line = 0;
            }
            if line > limit {
                self.output.extend(b"=\n")?;
                line = 0;
            }
        }
        if line > 0 {
            self.output.extend(b"=\n")?;
        }
        Ok(())
    }

    fn pack_base64(&mut self, token: &PackToken) -> ByteResult<()> {
        if self.source.is_empty() {
            return Ok(());
        }
        let count = if !token.star && (token.count == 0 || token.count >= 3) { token.count as usize } else { 45 };
        let per_line = (count / 3).wrapping_mul(4);
        let mut pushed: usize = 0;
        let mut emit = |output: &mut Bytes, byte: u8| -> ByteResult<()> {
            pushed = pushed.wrapping_add(1);
            output.push(byte)?;
            if pushed.checked_rem(per_line) == Some(0) {
                output.push(b'\n')?;
            }
            Ok(())
        };
        while !self.at_end() {
            let available = self.source.len().wrapping_sub(self.index);
            let first = self.next() as u32;
            let second = self.next() as u32;
            let third = self.next() as u32;
            let bits = first << 16 | second << 8 | third;
            emit(self.output, base64_character(bits >> 18))?;
            emit(self.output, base64_character(bits >> 12))?;
            emit(self.output, if available >= 2 { base64_character(bits >> 6) } else { b'=' })?;
            emit(self.output, if available >= 3 { base64_character(bits) } else { b'=' })?;
        }
        if count > 0 && self.output.len() > self.start && self.output.last() != Some(b'\n') {
            self.output.push(b'\n')?;
        }
        Ok(())
    }

    fn pack_uuencoded(&mut self, token: &PackToken) -> ByteResult<()> {
        let fixed = !token.star && token.count > 2;
        let count = if fixed {
            let count = token.count as usize;
            count.wrapping_sub(count % 3)
        } else {
            45
        };
        while !self.at_end() {
            let first_index = self.index;
            let line_start = self.output.len();
            let consumed = |packer: &Self| packer.index.min(packer.source.len()).wrapping_sub(first_index);
            while !self.at_end() && consumed(self) < count {
                let first = self.next();
                let second = self.next();
                let third = self.next();
                self.output.extend(&[
                    uu_character(first >> 2),
                    uu_character(first << 4 | second >> 4),
                    uu_character(second << 2 | third >> 6),
                    uu_character(third),
                ])?;
            }
            let length = if fixed { consumed(self) } else { count.min(consumed(self)) };
            self.output.insert(line_start, uu_character(length as u8))?;
            self.output.push(b'\n')?;
        }
        Ok(())
    }

    fn pack(&mut self, token: &PackToken, pointer: usize) -> ByteResult<()> {
        match token.directive as u8 {
            b'a' => self.repeat(token, |packer| packer.pack_byte(0))?,
            b'A' => self.repeat(token, |packer| packer.pack_byte(b' '))?,
            b'b' => self.repeat(token, |packer| packer.pack_bit(false))?,
            b'B' => self.repeat(token, |packer| packer.pack_bit(true))?,
            b'h' => self.repeat(token, |packer| packer.pack_nibble(false))?,
            b'H' => self.repeat(token, |packer| packer.pack_nibble(true))?,
            b'M' => self.pack_quoted_printable(token)?,
            b'm' => self.pack_base64(token)?,
            b'u' => self.pack_uuencoded(token)?,
            b'P' | b'p' => {
                let mut position = 0;
                while position < POINTER_SIZE {
                    let byte_index = if NATIVE_LITTLE_ENDIAN { position } else { POINTER_SIZE.wrapping_sub(1).wrapping_sub(position) };
                    self.output.push((pointer.rotate_right(byte_index.wrapping_mul(8) as u32) & 0xFF) as u8)?;
                    position = position.wrapping_add(1);
                }
            }
            _ => {
                if token.star {
                    while !self.at_end() {
                        self.pack_byte(0)?;
                    }
                    if self.output.len() == self.start || self.output.last() != Some(0) {
                        self.output.push(0)?;
                    }
                } else {
                    self.repeat(token, |packer| packer.pack_byte(0))?;
                }
            }
        }
        Ok(())
    }
}

// The low 64 bits of an Integer's two's complement representation.
fn low_bits(value: Value) -> u64 {
    if let Some(number) = value.as_fixnum() {
        return number as u64;
    }
    let (words, negative) = crate::bignum::limbs(&value);
    let count = words.len();
    let word = |index: usize| if index < count { words.get(index).copied().unwrap_or(0) as u64 } else { 0 };
    let magnitude = word(0) | word(1) << 32;
    if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    }
}

fn is_negative(value: Value) -> bool {
    if let Some(number) = value.as_fixnum() {
        return number < 0;
    }
    crate::bignum::limbs(&value).1
}

fn push_word(output: &mut Bytes, word: u64, size: usize, little_endian: bool) -> ByteResult<()> {
    let mut position = 0;
    while position < size {
        let byte_index = if little_endian { position } else { size.wrapping_sub(1).wrapping_sub(position) };
        output.push((word.rotate_right(byte_index.wrapping_mul(8) as u32) & 0xFF) as u8)?;
        position = position.wrapping_add(1);
    }
    Ok(())
}

// Appends the BER-compressed form of a nonnegative Integer.
fn push_ber(output: &mut Bytes, value: Value) -> ByteResult<()> {
    let start = output.len();
    let single;
    let words: &[u32] = if let Some(number) = value.as_fixnum() {
        single = [number as u32, (number as u64 >> 32) as u32];
        &single
    } else {
        crate::bignum::limbs(&value).0
    };
    let count = words.len();
    let total_bits = count.wrapping_mul(32);
    let mut bit: usize = 0;
    let mut first = true;
    loop {
        let mut group: u8 = 0;
        let mut offset = 0;
        while offset < 7 {
            let position = bit.wrapping_add(offset);
            if position < total_bits {
                let word = words.get(position / 32).copied().unwrap_or(0);
                if word.rotate_right((position % 32) as u32) & 1 == 1 {
                    group |= 1u8.rotate_left(offset as u32);
                }
            }
            offset = offset.wrapping_add(1);
        }
        bit = bit.wrapping_add(7);
        output.push(if first { group } else { group | 0x80 })?;
        first = false;
        // Stop once no set bits remain above the groups written so far.
        let mut remaining = false;
        let mut position = bit;
        while position < total_bits {
            let word = words.get(position / 32).copied().unwrap_or(0);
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
    Ok(())
}

fn push_utf8(output: &mut Bytes, codepoint: u32) -> ByteResult<()> {
    if codepoint < 0x80 {
        output.push(codepoint as u8)?;
    } else if codepoint < 0x800 {
        output.extend(&[0xC0 | (codepoint >> 6 & 0x1F) as u8, 0x80 | (codepoint & 0x3F) as u8])?;
    } else if codepoint < 0x10000 {
        output.extend(&[0xE0 | (codepoint >> 12 & 0x0F) as u8, 0x80 | (codepoint >> 6 & 0x3F) as u8, 0x80 | (codepoint & 0x3F) as u8])?;
    } else {
        output.extend(&[
            0xF0 | (codepoint >> 18 & 0x07) as u8,
            0x80 | (codepoint >> 12 & 0x3F) as u8,
            0x80 | (codepoint >> 6 & 0x3F) as u8,
            0x80 | (codepoint & 0x3F) as u8,
        ])?;
    }
    Ok(())
}

struct Packer {
    env: crate::env::EnvRef,
    source: Value,
    index: usize,
    start: usize,
    output: Bytes,
    encoding: PackEncoding,
    associates: Value,
}

impl Packer {
    fn error(&self, error: PackError, value: Value, detail: i64) -> RubyResult<Value> {
        pack_error(self.env, error, value, detail)
    }

    fn length(&self) -> usize {
        Gc::<ArrayObject>::from_value(self.source).map_or(0, |array| array.len())
    }

    fn at_end(&self) -> bool {
        self.index >= self.length()
    }

    fn item(&self) -> Value {
        Gc::<ArrayObject>::from_value(self.source).and_then(|array| array.get(self.index)).unwrap_or(Value::NIL)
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
        if responds_to(self.env, item, c"to_str")? {
            return coerce_value(self.env, item, ValueConversion::String).map(Some);
        }
        if directive == b'M' && responds_to(self.env, item, c"to_s")? {
            let converted = send_without_arguments(self.env, item, c"to_s")?;
            if crate::object::is_string(converted) {
                return Ok(Some(converted));
            }
            return coerce_value(self.env, converted, ValueConversion::Stringify).map(Some);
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
        // `p` and `P` pack the String's own address; the bytes are a copy.
        let (copy, address) = match string {
            Some(string) => {
                let pointer = string.to_bits() as *mut c_void;
                (crate::string_object::string_to_vec(pointer), crate::string_object::string_bytes_address(pointer) as usize)
            }
            None => (alloc::vec::Vec::new(), 0),
        };
        let length = copy.len();
        if directive == b'P' && string.is_some() && token.count >= 0 && token.count as usize > length {
            self.error(PackError::ShortPointerBuffer, Value::from_fixnum(length as i64), token.count as i64)?;
        }
        let start = self.output.len();
        StringPacker { source: &copy, index: 0, output: &mut self.output, start }.pack(token, address)?;
        if directive == b'p' || directive == b'P' {
            if self.associates.is_nil() {
                self.associates = Gc::<ArrayObject>::create(1)?.1;
            }
            crate::array_object::collect_array_element(self.associates, item);
        }
        if matches!(directive, b'm' | b'M' | b'u') {
            self.encoding = PackEncoding::Ascii;
        }
        self.index = self.index.wrapping_add(1);
        Ok(())
    }

    fn pack_integers(&mut self, token: &PackToken) -> RubyResult<()> {
        let directive = token.directive as u8;
        let little = token.endianness == Endianness::Little || (token.endianness == Endianness::Native && NATIVE_LITTLE_ENDIAN);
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
            let integer = coerce_value(packer.env, item, ValueConversion::Integer)?;
            match directive {
                b'U' => {
                    let number = integer.as_fixnum();
                    match number {
                        Some(number) if (0..=0xFFFF_FFFF).contains(&number) => push_utf8(&mut packer.output, number as u32)?,
                        _ => {
                            packer.error(PackError::UnicodeRange, integer, 0)?;
                        }
                    }
                }
                b'r' | b'R' => {
                    let signed = directive == b'r';
                    if !signed && is_negative(integer) {
                        return crate::integer_methods::integer_error(packer.env, c"ArgumentError", c"can't compress negative numbers");
                    }
                    let mut value = integer;
                    loop {
                        let byte = (low_bits(value) & 0x7f) as u8;
                        value = crate::send_operation(packer.env, value, c">>", Value::from_fixnum(7))?;
                        let extension = if signed && byte & 0x40 != 0 { -1 } else { 0 };
                        if value.as_fixnum() == Some(extension) {
                            packer.output.push(byte)?;
                            break;
                        }
                        packer.output.push(byte | 0x80)?;
                    }
                }
                b'w' => {
                    if is_negative(integer) {
                        packer.error(PackError::NegativeCompression, integer, 0)?;
                    }
                    push_ber(&mut packer.output, integer)?;
                }
                _ => push_word(&mut packer.output, low_bits(integer), size, little)?,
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
                integer_ratio_to_float(packer.env, numerator, denominator, 0)?
            } else if let Some(number) = float_operand(item) {
                number
            } else {
                conversion_error(packer.env, item, c"Float", ConversionError::Missing)?;
                0.0
            };
            let word = if size == 4 { (number as f32).to_bits() as u64 } else { number.to_bits() };
            push_word(&mut packer.output, word, size, little)?;
            Ok(())
        })
    }

    fn pack_token(&mut self, directives: Value, token: &PackToken) -> RubyResult<()> {
        if token.misplaced_modifier != 0 {
            misplaced_modifier_error(self.env, token.misplaced_modifier)?;
        }
        let count = if token.count < 0 { 1 } else { token.count as usize };
        match if token.unknown { 0 } else { token.directive as u8 } {
            b'A' | b'a' | b'B' | b'b' | b'H' | b'h' | b'M' | b'm' | b'P' | b'p' | b'u' | b'Z' => self.pack_string(token),
            b'C' | b'c' | b'I' | b'i' | b'J' | b'j' | b'L' | b'l' | b'N' | b'n' | b'Q' | b'q' | b'S' | b's' | b'U' | b'V' | b'v' | b'w'
            | b'r' | b'R' => self.pack_integers(token),
            b'D' | b'd' | b'E' | b'e' | b'F' | b'f' | b'G' | b'g' => self.pack_floats(token),
            b'x' | b'@' if token.native_size || token.directive as u8 == b'x' => {
                if !token.star {
                    let mut remaining = if token.native_size { token.padding(self.env, self.output.len(), self.start)? } else { count };
                    while remaining > 0 {
                        self.output.push(0)?;
                        remaining = remaining.wrapping_sub(1);
                    }
                }
                Ok(())
            }
            b'X' => {
                if !token.star {
                    if self.output.len() == 0 || self.output.len() < count {
                        self.error(PackError::OutsideString, Value::NIL, 0)?;
                    }
                    self.output.truncate(self.output.len().wrapping_sub(count));
                }
                Ok(())
            }
            b'@' => {
                while self.output.len() < count {
                    self.output.push(0)?;
                }
                self.output.truncate(count);
                Ok(())
            }
            _ => unknown_pack_directive(self.env, directives, token.directive, false),
        }
    }
}

fn array_pack(env: crate::env::EnvRef, source: Value, directives: Value, result: Value) -> RubyResult<Value> {
    let buffer = result.to_bits() as *mut c_void;
    let outcome = (|| {
        let mut packer =
            Packer { env, source, index: 0, start: 0, output: Bytes::new(), encoding: PackEncoding::Unchanged, associates: Value::NIL };
        let existing_copy = crate::string_object::string_to_vec(buffer);
        let (existing, existing_length) = (&existing_copy[..], existing_copy.len());
        let mut offset = 0;
        packer.start = existing_length;
        while offset < existing_length {
            packer.output.push(existing[offset])?;
            offset = offset.wrapping_add(1);
        }
        let span_copy = crate::string_object::string_to_vec(directives.to_bits() as *mut c_void);
        let mut parser = Directives::new(&span_copy);
        while let Some(token) = parser.next_token() {
            packer.pack_token(directives, &token)?;
        }
        crate::string_object::set_slice(buffer, &packer.output)?;
        match packer.encoding {
            PackEncoding::Utf8 => crate::string_object::set_encoding(buffer, crate::string_object::utf8_encoding()),
            PackEncoding::Ascii => crate::string_object::set_encoding(buffer, crate::encoding::nat_rust_ascii_encoding()),
            PackEncoding::Unchanged => {}
        }
        crate::string_object::set_associated(buffer, packer.associates);
        Ok(result)
    })();
    outcome
}

crate::rust_method::rust_method!(nat_rust_array_pack_method, |env, array, args, keywords, _| {
    use crate::string_object::{nat_rust_ascii_encoding, nat_rust_binary_encoding, string_from_slice};
    let mut directives = args.get(0);
    if !crate::object::is_string(directives) {
        directives = crate::value::coerce_value(env, directives, crate::value::ValueConversion::String)?;
    }
    if crate::string_object::string_length_at(directives.to_bits() as *mut c_void) == 0 {
        return string_from_slice(b"", nat_rust_ascii_encoding());
    }
    let buffer = match keywords.get(0) {
        Some(buffer) => {
            if !crate::object::is_string(buffer) {
                let message = crate::format_start(c"buffer must be String, not ")?;
                let class = crate::send_with_arguments(env, buffer, c"class", &[])?;
                let name = crate::send_with_arguments(env, class, c"inspect", &[])?;
                crate::send_with_arguments(env, message, c"<<", &[name])?;
                let error = crate::top_level_constant(env, c"TypeError")?;
                let exception = crate::send_with_arguments(env, error, c"new", &[message])?;
                return crate::env::raise_exception(env, exception);
            }
            crate::assert_not_frozen(env, buffer)?;
            buffer
        }
        None => string_from_slice(b"", nat_rust_binary_encoding())?,
    };
    array_pack(env, array, directives, buffer)
});

fn pack_error(env: crate::env::EnvRef, error: PackError, value: Value, detail: i64) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = match error {
        PackError::TooFewArguments => raise(env, c"ArgumentError", &[Part::Text(b"too few arguments")]),
        PackError::NilString => raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of nil into String")]),
        PackError::NotString => {
            raise(env, c"TypeError", &[Part::Text(b"no implicit conversion of "), Part::ClassOf(value), Part::Text(b" into String")])
        }
        PackError::ShortPointerBuffer => {
            let parts = [
                Part::Text(b"too short buffer for P("),
                Part::Display(value),
                Part::Text(b" for "),
                Part::Integer(detail),
                Part::Text(b")"),
            ];
            raise(env, c"ArgumentError", &parts)
        }
        PackError::UnicodeRange => raise(env, c"RangeError", &[Part::Text(b"pack(U): value out of range")]),
        PackError::NegativeCompression => raise(env, c"ArgumentError", &[Part::Text(b"can't compress negative numbers")]),
        PackError::OutsideString => raise(env, c"ArgumentError", &[Part::Text(b"X outside of string")]),
    };
    outcome
}

/// Raises ArgumentError with `message`.
pub(crate) fn argument_error_bytes<T>(env: crate::env::EnvRef, message: &[u8]) -> RubyResult<T> {
    crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(message)])
}
