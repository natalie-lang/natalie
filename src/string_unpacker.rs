// String#unpack and String#unpack1.

use crate::{
    array_object::ArrayHandle,
    array_packer::{Directives, Endianness, PackToken},
    encoding::{utf8_decode, utf8_next_char},
    float_object::box_float,
    integer_methods::box_integer_magnitude,
    read_outcome, read_value_outcome, send_operation,
    string_object::{allocate_sized_string, nat_rust_ascii_encoding, nat_rust_binary_encoding},
    write_value_outcome, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_void};

extern "C" {
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_collect_array_element(array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn nat_rust_pack_argument_error(
        env: *mut c_void, message: *const c_char, length: usize, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_unknown_unpack_directive(
        env: *mut c_void, directives: *mut c_void, directive: i8, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_unpack_pointer(
        env: *mut c_void, source: *mut c_void, pointer: usize, length: i32, limited: bool,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

const NATIVE_LITTLE_ENDIAN: bool = cfg!(target_endian = "little");
const POINTER_SIZE: usize = core::mem::size_of::<usize>();

fn argument_error(env: *mut c_void, message: &[u8], native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_pack_argument_error(env, message.as_ptr().cast(), message.len(), native_exception, &mut detail)
    };
    read_value_outcome(status, detail)
}

// Receives the bytes a decoder produces. The first pass counts them so the
// second can write into a string of the right size.
trait Sink {
    fn push(&mut self, byte: u8);
}

struct Counter(usize);

impl Sink for Counter {
    fn push(&mut self, _: u8) {
        self.0 = self.0.wrapping_add(1);
    }
}

struct Writer {
    bytes: *mut u8,
    length: usize,
    capacity: usize,
}

impl Sink for Writer {
    fn push(&mut self, byte: u8) {
        if self.length < self.capacity {
            unsafe { self.bytes.wrapping_add(self.length).write(byte) };
            self.length = self.length.wrapping_add(1);
        }
    }
}

struct Unpacker {
    env: *mut c_void,
    source: *mut c_void,
    index: usize,
    native_exception: *mut c_void,
    single: bool,
    first: Option<Value>,
    array: Value,
}

impl Unpacker {
    fn bytes(&self) -> *const u8 {
        unsafe { nat_rust_string_bytes(self.source) }
    }

    fn length(&self) -> usize {
        unsafe { nat_rust_string_length(self.source) }
    }

    fn at_end(&self) -> bool {
        self.index >= self.length()
    }

    fn byte_at(&self, index: usize) -> u8 {
        if index >= self.length() {
            return 0;
        }
        unsafe { self.bytes().wrapping_add(index).read() }
    }

    fn next_byte(&mut self) -> u8 {
        if self.at_end() {
            return 0;
        }
        let byte = self.byte_at(self.index);
        self.index = self.index.wrapping_add(1);
        byte
    }

    fn peek_byte(&self) -> u8 {
        self.byte_at(self.index)
    }

    fn append(&mut self, value: Value) -> RubyResult<()> {
        let Some(first) = self.first else {
            self.first = Some(value);
            return Ok(());
        };
        if self.single {
            return Ok(());
        }
        if self.array.is_nil() {
            self.array = ArrayHandle::create(2, self.native_exception)?.1;
            self.push(first)?;
        }
        self.push(value)
    }

    fn push(&mut self, value: Value) -> RubyResult<()> {
        let mut detail = 0;
        let status = unsafe { nat_rust_collect_array_element(self.array, value, self.native_exception, &mut detail) };
        read_outcome(status, detail).map(|_| ())
    }

    fn append_slice(&mut self, start: usize, length: usize) -> RubyResult<()> {
        let encoding = unsafe { nat_rust_binary_encoding() };
        let (string, bytes) = allocate_sized_string(length, encoding, self.native_exception)?;
        let mut offset = 0;
        // Read the source after allocation, which can run the collector.
        while offset < length {
            unsafe { bytes.wrapping_add(offset).write(self.byte_at(start.wrapping_add(offset))) };
            offset = offset.wrapping_add(1);
        }
        self.append(string)
    }

    // Runs the decoder twice from the same position: once to size the
    // string and once to fill it.
    fn append_decoded(
        &mut self, ascii: bool, mut decode: impl FnMut(&mut Self, &mut dyn Sink) -> RubyResult<()>,
    ) -> RubyResult<()> {
        let start = self.index;
        let mut counter = Counter(0);
        decode(self, &mut counter)?;
        let end = self.index;
        let encoding = unsafe { if ascii { nat_rust_ascii_encoding() } else { nat_rust_binary_encoding() } };
        let (string, bytes) = allocate_sized_string(counter.0, encoding, self.native_exception)?;
        self.index = start;
        decode(self, &mut Writer { bytes, length: 0, capacity: counter.0 })?;
        self.index = end;
        self.append(string)
    }

    // Visits bytes as Ruby's string directives do and returns how many were
    // consumed. The handler returns false to stop.
    fn take_bytes(&mut self, token: &PackToken, mut handler: impl FnMut(&mut Self, u8) -> bool) -> usize {
        let start = self.index;
        if token.star {
            while !self.at_end() {
                let byte = self.next_byte();
                if !handler(self, byte) {
                    break;
                }
            }
        } else if token.count != -1 {
            let mut remaining = token.count;
            while remaining > 0 && !self.at_end() {
                remaining = remaining.wrapping_sub(1);
                let byte = self.next_byte();
                if !handler(self, byte) {
                    break;
                }
            }
        } else if !self.at_end() {
            let byte = self.next_byte();
            handler(self, byte);
        }
        self.index.wrapping_sub(start)
    }

    fn skip_short_count(&mut self, token: &PackToken, consumed: usize) {
        if token.count > 0 && (consumed as i64) < token.count as i64 {
            self.index = self.index.wrapping_add((token.count as usize).wrapping_sub(consumed));
        }
    }

    fn unpack_string(&mut self, token: &PackToken, trim: bool, stop_at_null: bool) -> RubyResult<()> {
        if self.at_end() {
            return self.append_slice(0, 0);
        }
        let start = self.index;
        let consumed = self.take_bytes(token, |_, byte| !stop_at_null || byte != 0);
        let mut length = consumed;
        if stop_at_null && length > 0 && self.byte_at(start.wrapping_add(length).wrapping_sub(1)) == 0 {
            length = length.wrapping_sub(1);
        }
        if trim {
            while length > 0 && matches!(self.byte_at(start.wrapping_add(length).wrapping_sub(1)), 0 | b' ') {
                length = length.wrapping_sub(1);
            }
        }
        if stop_at_null {
            self.skip_short_count(token, consumed);
        }
        self.append_slice(start, length)
    }

    fn unpack_bits(&mut self, token: &PackToken, most_significant_first: bool) -> RubyResult<()> {
        let token = *token;
        self.append_decoded(true, |unpacker, sink| {
            let mut remaining = if token.star { 8 } else if token.count < 0 { 1 } else { token.count };
            while remaining > 0 && !unpacker.at_end() {
                let mut byte = unpacker.next_byte();
                let mut bit = 0;
                while bit < remaining.min(8) {
                    let set = if most_significant_first { byte & 0x80 != 0 } else { byte & 1 != 0 };
                    sink.push(if set { b'1' } else { b'0' });
                    byte = if most_significant_first { byte << 1 } else { byte >> 1 };
                    bit = bit.wrapping_add(1);
                }
                remaining = if token.star {
                    8
                } else if remaining >= 8 {
                    remaining.wrapping_sub(8)
                } else {
                    0
                };
            }
            Ok(())
        })
    }

    fn unpack_hex(&mut self, token: &PackToken, high_first: bool) -> RubyResult<()> {
        let token = *token;
        self.append_decoded(true, |unpacker, sink| {
            let digit = |value: u8| if value < 10 { b'0'.wrapping_add(value) } else { b'a'.wrapping_add(value).wrapping_sub(10) };
            let mut emit = |byte: u8, both: bool| {
                let (first, second) = if high_first { (byte >> 4, byte & 0xF) } else { (byte & 0xF, byte >> 4) };
                sink.push(digit(first));
                if both {
                    sink.push(digit(second));
                }
            };
            if token.star {
                while !unpacker.at_end() {
                    emit(unpacker.next_byte(), true);
                }
            } else if token.count != 0 {
                let mut remaining = token.count.max(1);
                while remaining > 0 && !unpacker.at_end() {
                    emit(unpacker.next_byte(), remaining >= 2);
                    remaining = remaining.wrapping_sub(2);
                }
            }
            Ok(())
        })
    }

    fn unpack_integers(
        &mut self, token: &PackToken, size: usize, signed: bool, little_endian: bool,
    ) -> RubyResult<()> {
        let count = if token.count == -1 { 1 } else { token.count };
        let mut consumed = 0;
        while if token.star { !self.at_end() } else { consumed < count } {
            if self.index.wrapping_add(size) > self.length() {
                if !token.star {
                    self.append(Value::NIL)?;
                }
                self.index = self.index.wrapping_add(1);
            } else {
                let raw = self.read_word(size, little_endian, signed);
                let negative = signed && (raw as i64) < 0;
                let magnitude = if negative { (raw as i64).unsigned_abs() } else { raw };
                let value = box_integer_magnitude(magnitude, negative, self.native_exception)?;
                self.append(value)?;
            }
            consumed = consumed.wrapping_add(1);
        }
        Ok(())
    }

    // Reads `size` bytes at the cursor and advances past them. A signed word
    // is sign-extended to 64 bits.
    fn read_word(&mut self, size: usize, little_endian: bool, signed: bool) -> u64 {
        let at = |order: usize| {
            let position = if little_endian { size.wrapping_sub(1).wrapping_sub(order) } else { order };
            self.byte_at(self.index.wrapping_add(position)) as u64
        };
        let mut word = if signed && at(0) & 0x80 != 0 { u64::MAX } else { 0 };
        let mut order = 0;
        while order < size {
            word = word << 8 | at(order);
            order = order.wrapping_add(1);
        }
        self.index = self.index.wrapping_add(size);
        word
    }

    fn unpack_floats(&mut self, token: &PackToken, size: usize, little_endian: bool) -> RubyResult<()> {
        let count = if token.count == -1 { 1 } else { token.count };
        let mut consumed = 0;
        while if token.star { !self.at_end() } else { consumed < count } {
            if self.index.wrapping_add(size) > self.length() {
                if !token.star {
                    self.append(Value::NIL)?;
                }
                self.index = self.index.wrapping_add(1);
            } else {
                let raw = self.read_word(size, little_endian, false);
                let number = if size == 4 { f32::from_bits(raw as u32) as f64 } else { f64::from_bits(raw) };
                let value = box_float(number, self.native_exception)?;
                self.append(value)?;
            }
            consumed = consumed.wrapping_add(1);
        }
        Ok(())
    }

    fn unpack_bytes_as_integers(&mut self, token: &PackToken, signed: bool) -> RubyResult<()> {
        let count = if token.count == -1 { 1 } else { token.count };
        let mut consumed = 0;
        while if token.star { !self.at_end() } else { consumed < count } {
            if self.at_end() {
                self.append(Value::NIL)?;
            } else {
                let byte = self.next_byte();
                let number = if signed { byte as i8 as i64 } else { byte as i64 };
                self.append(Value::from_fixnum(number))?;
            }
            consumed = consumed.wrapping_add(1);
        }
        Ok(())
    }

    fn unpack_quoted_printable(&mut self) -> RubyResult<()> {
        self.append_decoded(false, |unpacker, sink| {
            while !unpacker.at_end() {
                let byte = unpacker.next_byte();
                if byte != b'=' {
                    sink.push(byte);
                    continue;
                }
                if unpacker.at_end() {
                    sink.push(b'=');
                    continue;
                }
                let next = unpacker.next_byte();
                if next == b'\n' {
                    continue;
                }
                if let (Some(high), Some(_)) = (hex_value(next), hex_value(unpacker.peek_byte())) {
                    let low = hex_value(unpacker.next_byte()).unwrap_or(0);
                    sink.push(high.wrapping_mul(16).wrapping_add(low));
                } else {
                    sink.push(b'=');
                    sink.push(next);
                }
            }
            Ok(())
        })
    }

    fn unpack_base64(&mut self, token: &PackToken) -> RubyResult<()> {
        let strict = token.count == 0;
        self.append_decoded(false, |unpacker, sink| {
            let env = unpacker.env;
            let native_exception = unpacker.native_exception;
            let next = |unpacker: &mut Self| -> RubyResult<u8> {
                loop {
                    if unpacker.at_end() {
                        return Ok(0);
                    }
                    let mut byte = unpacker.peek_byte();
                    if base64_value(byte).is_none() {
                        if strict {
                            argument_error(env, b"invalid base64", native_exception)?;
                        }
                        byte = b'\n';
                    }
                    unpacker.index = unpacker.index.wrapping_add(1);
                    if byte != b'\n' {
                        return Ok(byte);
                    }
                }
            };
            while !unpacker.at_end() {
                let a = next(unpacker)?;
                let b = next(unpacker)?;
                let c = next(unpacker)?;
                let d = next(unpacker)?;
                if a == 0 {
                    break;
                }
                if strict && (b == 0 || c == 0 || d == 0) {
                    argument_error(env, b"invalid base64", native_exception)?;
                }
                let value = |byte: u8| base64_value(byte).unwrap_or(0) as u32;
                let triplet = value(a) << 18 | value(b) << 12 | value(c) << 6 | value(d);
                sink.push((triplet >> 16) as u8);
                if c == 0 || c == b'=' {
                    break;
                }
                sink.push((triplet >> 8) as u8);
                if d == 0 || d == b'=' {
                    break;
                }
                sink.push(triplet as u8);
            }
            if !unpacker.at_end() && strict {
                argument_error(env, b"invalid base64", native_exception)?;
            }
            Ok(())
        })
    }

    fn unpack_uuencoded(&mut self) -> RubyResult<()> {
        self.append_decoded(false, |unpacker, sink| {
            let mut count: i64 = 0;
            while !unpacker.at_end() {
                if count == 0 {
                    let length = unpacker.next_byte();
                    if length < 32 || length > 95 {
                        break;
                    }
                    count = (length as i64).wrapping_sub(32);
                    if count == 0 {
                        break;
                    }
                }
                let sextet = |byte: u8| (byte.max(b' ').wrapping_sub(32)) % 64;
                let a = sextet(unpacker.next_byte());
                let b = sextet(unpacker.next_byte());
                let c = sextet(unpacker.next_byte());
                let d = sextet(unpacker.next_byte());
                while unpacker.peek_byte() == b'\n' {
                    unpacker.next_byte();
                }
                let decoded = [a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d];
                let mut position = 0;
                while let Some(&byte) = decoded.get(position) {
                    sink.push(byte);
                    count = count.wrapping_sub(1);
                    if count == 0 {
                        break;
                    }
                    position = position.wrapping_add(1);
                }
            }
            Ok(())
        })
    }

    fn unpack_utf8(&mut self, token: &PackToken) -> RubyResult<()> {
        let count = if token.count == -1 { 1 } else { token.count };
        let mut consumed = 0;
        while !self.at_end() && (token.star || consumed < count) {
            let start = self.index;
            let length = self.length();
            let (valid, size) = unsafe { utf8_next_char(self.bytes(), length, &mut self.index) };
            if !valid {
                argument_error(self.env, b"malformed UTF-8 character", self.native_exception)?;
            }
            let codepoint = unsafe { utf8_decode(self.bytes().wrapping_add(start), size) };
            self.append(Value::from_fixnum(codepoint))?;
            consumed = consumed.wrapping_add(1);
        }
        Ok(())
    }

    fn unpack_ber(&mut self, token: &PackToken) -> RubyResult<()> {
        let mut failure = None;
        let consumed = {
            let mut handler = |unpacker: &mut Self, mut byte: u8| -> bool {
                let mut result = Value::from_fixnum(0);
                let mut pending: u64 = 0;
                let mut bits: u32 = 0;
                let outcome = (|| -> RubyResult<()> {
                    loop {
                        // Fold the low bits into a Ruby Integer before they
                        // could overflow a fixnum.
                        if bits >= 56 {
                            result = combine(unpacker, result, pending, bits)?;
                            pending = 0;
                            bits = 0;
                        }
                        pending = pending << 7 | (byte & 0x7F) as u64;
                        bits = bits.wrapping_add(7);
                        if byte & 0x80 == 0 {
                            break;
                        }
                        byte = unpacker.next_byte();
                    }
                    result = combine(unpacker, result, pending, bits)?;
                    unpacker.append(result)
                })();
                if let Err(error) = outcome {
                    failure = Some(error);
                    return false;
                }
                !unpacker.at_end()
            };
            self.take_bytes(token, &mut handler)
        };
        if let Some(error) = failure {
            return Err(error);
        }
        self.skip_short_count(token, consumed);
        Ok(())
    }

    fn move_back(&mut self, token: &PackToken) -> RubyResult<()> {
        let distance = if token.star {
            self.length().wrapping_sub(self.index) as i64
        } else if token.count < 0 {
            1
        } else {
            token.count as i64
        };
        let position = (self.index as i64).wrapping_sub(distance);
        if position < 0 {
            argument_error(self.env, b"X outside of string", self.native_exception)?;
        }
        self.index = position as usize;
        Ok(())
    }

    fn move_forward(&mut self, token: &PackToken) -> RubyResult<()> {
        let position = if token.star {
            self.length()
        } else {
            self.index.wrapping_add(if token.count < 0 { 1 } else { token.count as usize })
        };
        if position > self.length() {
            argument_error(self.env, b"x outside of string", self.native_exception)?;
        }
        self.index = position;
        Ok(())
    }

    fn move_to(&mut self, token: &PackToken) -> RubyResult<()> {
        if token.star {
            return Ok(());
        }
        if token.count < 0 {
            self.index = 0;
            return Ok(());
        }
        let position = token.count as usize;
        if position > self.length() {
            argument_error(self.env, b"@ outside of string", self.native_exception)?;
        }
        self.index = position;
        Ok(())
    }

    fn unpack_pointer(&mut self, token: &PackToken, limited: bool) -> RubyResult<()> {
        if self.index.wrapping_add(POINTER_SIZE) > self.length() {
            return self.append(Value::NIL);
        }
        let address = self.read_word(POINTER_SIZE, NATIVE_LITTLE_ENDIAN, false) as usize;
        let mut detail = 0;
        let status = unsafe {
            nat_rust_unpack_pointer(self.env, self.source, address, token.count, limited, self.native_exception, &mut detail)
        };
        let value = read_value_outcome(status, detail)?;
        self.append(value)
    }

    fn unpack_token(&mut self, directives: *mut c_void, token: &PackToken) -> RubyResult<()> {
        if token.misplaced_modifier != 0 {
            let mut message = *b"'?' allowed only after types sSiIlLqQjJ";
            if let Some(slot) = message.get_mut(1) {
                *slot = token.misplaced_modifier as u8;
            }
            argument_error(self.env, &message, self.native_exception)?;
        }
        let little = token.endianness == Endianness::Little
            || (token.endianness == Endianness::Native && NATIVE_LITTLE_ENDIAN);
        let long_size = if token.native_size { core::mem::size_of::<core::ffi::c_long>() } else { 4 };
        match if token.unknown { 0 } else { token.directive as u8 } {
            b'A' => self.unpack_string(token, true, false),
            b'a' => self.unpack_string(token, false, false),
            b'Z' => self.unpack_string(token, false, true),
            b'B' => self.unpack_bits(token, true),
            b'b' => self.unpack_bits(token, false),
            b'C' => self.unpack_bytes_as_integers(token, false),
            b'c' => self.unpack_bytes_as_integers(token, true),
            b'D' | b'd' => self.unpack_floats(token, 8, NATIVE_LITTLE_ENDIAN),
            b'E' => self.unpack_floats(token, 8, true),
            b'e' => self.unpack_floats(token, 4, true),
            b'F' | b'f' => self.unpack_floats(token, 4, NATIVE_LITTLE_ENDIAN),
            b'G' => self.unpack_floats(token, 8, false),
            b'g' => self.unpack_floats(token, 4, false),
            b'H' => self.unpack_hex(token, true),
            b'h' => self.unpack_hex(token, false),
            b'I' => self.unpack_integers(token, 4, false, little),
            b'i' => self.unpack_integers(token, 4, true, little),
            b'J' => self.unpack_integers(token, POINTER_SIZE, false, little),
            b'j' => self.unpack_integers(token, POINTER_SIZE, true, little),
            b'L' => self.unpack_integers(token, long_size, false, little),
            b'l' => self.unpack_integers(token, long_size, true, little),
            b'M' => self.unpack_quoted_printable(),
            b'm' => self.unpack_base64(token),
            b'N' => self.unpack_integers(token, 4, false, false),
            b'n' => self.unpack_integers(token, 2, false, false),
            b'P' => self.unpack_pointer(token, true),
            b'p' => self.unpack_pointer(token, false),
            b'Q' => self.unpack_integers(token, 8, false, little),
            b'q' => self.unpack_integers(token, 8, true, little),
            b'S' => self.unpack_integers(token, 2, false, little),
            b's' => self.unpack_integers(token, 2, true, little),
            b'U' => self.unpack_utf8(token),
            b'u' => self.unpack_uuencoded(),
            b'V' => self.unpack_integers(token, 4, false, true),
            b'v' => self.unpack_integers(token, 2, false, true),
            b'w' => self.unpack_ber(token),
            b'X' => self.move_back(token),
            b'x' => self.move_forward(token),
            b'@' => self.move_to(token),
            _ => {
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_unknown_unpack_directive(self.env, directives, token.directive, self.native_exception, &mut detail)
                };
                read_outcome(status, detail).map(|_| ())
            }
        }
    }
}

fn combine(unpacker: &Unpacker, result: Value, pending: u64, bits: u32) -> RubyResult<Value> {
    let low = box_integer_magnitude(pending, false, unpacker.native_exception)?;
    if result.as_fixnum() == Some(0) {
        return Ok(low);
    }
    let shifted = send_operation(unpacker.env, result, c"<<", Value::from_fixnum(bits as i64), unpacker.native_exception)?;
    send_operation(unpacker.env, shifted, c"|", low, unpacker.native_exception)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte.wrapping_sub(b'0')),
        b'a'..=b'f' => Some(byte.wrapping_sub(b'a').wrapping_add(10)),
        b'A'..=b'F' => Some(byte.wrapping_sub(b'A').wrapping_add(10)),
        _ => None,
    }
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte.wrapping_sub(b'A')),
        b'a'..=b'z' => Some(byte.wrapping_sub(b'a').wrapping_add(26)),
        b'0'..=b'9' => Some(byte.wrapping_sub(b'0').wrapping_add(52)),
        b'+' => Some(62),
        b'/' => Some(63),
        b'=' => Some(0),
        _ => None,
    }
}

/// # Safety
///
/// The environment, source string, and directives string stay live across
/// allocation. Both outcome slots must be writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_string_unpack(
    env: *mut c_void, source: *mut c_void, directives: *mut c_void, offset: usize, single: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut unpacker = Unpacker {
            env,
            source,
            index: offset,
            native_exception,
            single,
            first: None,
            array: Value::NIL,
        };
        let mut parser = unsafe { Directives::new(nat_rust_string_bytes(directives), nat_rust_string_length(directives)) };
        while let Some(token) = parser.next_token() {
            unpacker.unpack_token(directives, &token)?;
            if single && unpacker.first.is_some() {
                break;
            }
            if token.misplaced_modifier != 0 {
                break;
            }
        }
        if single {
            return Ok(unpacker.first.unwrap_or(Value::NIL));
        }
        if !unpacker.array.is_nil() {
            return Ok(unpacker.array);
        }
        let (_, array) = ArrayHandle::create(1, native_exception)?;
        if let Some(first) = unpacker.first {
            unpacker.array = array;
            unpacker.push(first)?;
        }
        Ok(array)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
