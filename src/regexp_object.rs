use crate::{
    env::nat_rust_env_set_last_match, nat_rust_visit_cell, read_outcome, read_value_outcome,
    string_object::{coerce_string_index, regexp_start_byte}, write_outcome, write_value_outcome,
    Block, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
enum PatternError {
    None,
    UnicodeList,
    UnicodeRange,
    UnicodeEscape,
    HexEscape,
    ShortEscape,
}

struct PatternOutput(*mut u8);

impl PatternOutput {
    fn push(&mut self, byte: u8) {
        // The caller reserves two output bytes per input byte plus one.
        unsafe {
            self.0.write(byte);
            self.0 = self.0.add(1);
        }
    }

    fn push_codepoint(&mut self, character: char) {
        if character.is_ascii() {
            // Let Onigmo decode the byte as a literal, even inside a character
            // class or an extended-mode pattern.
            let digit = |value: u8| {
                if value < 10 { b'0'.wrapping_add(value) } else { b'a'.wrapping_add(value.wrapping_sub(10)) }
            };
            let byte = character as u8;
            self.push(b'\\');
            self.push(b'x');
            self.push(digit(byte >> 4));
            self.push(digit(byte & 15));
            return;
        }

        // The object-only build does not link the failure path of encode_utf8.
        let codepoint = character as u32;
        let continuation = |bits| 0x80 | (bits as u8 & 0x3f);
        if codepoint < 0x800 {
            self.push(0xc0 | (codepoint >> 6) as u8);
        } else if codepoint < 0x10000 {
            self.push(0xe0 | (codepoint >> 12) as u8);
            self.push(continuation(codepoint >> 6));
        } else {
            self.push(0xf0 | (codepoint >> 18) as u8);
            self.push(continuation(codepoint >> 12));
            self.push(continuation(codepoint >> 6));
        }
        self.push(continuation(codepoint));
    }
}

fn hex_digit(byte: u8) -> Option<u32> {
    match byte.to_ascii_lowercase() {
        b'0'..=b'9' => Some(u32::from(byte.wrapping_sub(b'0'))),
        byte @ b'a'..=b'f' => Some(u32::from(byte.wrapping_sub(b'a').wrapping_add(10))),
        _ => None,
    }
}

fn prepare_unicode_list(
    input: &mut impl Iterator<Item = u8>, output: &mut PatternOutput, fixed_encoding: &mut bool,
) -> Result<(), PatternError> {
    let mut next = input.next();
    loop {
        while matches!(next, Some(byte) if byte.is_ascii_whitespace() || byte == b'\x0b') {
            next = input.next();
        }

        let mut codepoint = 0;
        let mut digits = 0u8;
        while let Some(digit) = next.and_then(hex_digit) {
            if digits == 6 {
                return Err(PatternError::UnicodeRange);
            }
            digits = digits.wrapping_add(1);
            codepoint = (codepoint << 4) | digit;
            next = input.next();
        }
        if digits == 0 {
            return Err(PatternError::UnicodeList);
        }
        let character = char::from_u32(codepoint).ok_or(PatternError::UnicodeRange)?;
        *fixed_encoding |= !character.is_ascii();
        output.push_codepoint(character);

        while matches!(next, Some(byte) if byte.is_ascii_whitespace() || byte == b'\x0b') {
            next = input.next();
        }
        match next {
            Some(b'}') => return Ok(()),
            Some(byte) if byte.is_ascii_hexdigit() => {}
            _ => return Err(PatternError::UnicodeList),
        }
    }
}

fn prepare_pattern(
    bytes: &[u8], output: &mut PatternOutput, fixed_encoding: &mut bool,
) -> Result<(), PatternError> {
    let mut input = bytes.iter().copied();
    while let Some(byte) = input.next() {
        if byte != b'\\' {
            *fixed_encoding |= !byte.is_ascii();
            output.push(byte);
            continue;
        }
        let escape = input.next().ok_or(PatternError::ShortEscape)?;
        if escape == b'u' {
            let first = input.next().ok_or(PatternError::UnicodeEscape)?;
            if first == b'{' {
                prepare_unicode_list(&mut input, output, fixed_encoding)?;
                continue;
            }
            if !first.is_ascii_hexdigit() {
                return Err(PatternError::UnicodeEscape);
            }
            output.push(b'\\');
            output.push(b'u');
            output.push(first);
            let mut remaining = 3u8;
            while remaining != 0 {
                let digit = input.next().filter(u8::is_ascii_hexdigit).ok_or(PatternError::UnicodeEscape)?;
                output.push(digit);
                remaining = remaining.wrapping_sub(1);
            }
            *fixed_encoding = true;
            continue;
        }

        output.push(b'\\');
        output.push(escape);
        match escape {
            b'p' => {
                *fixed_encoding = true;
                if let Some(byte) = input.next() {
                    output.push(byte);
                    if byte == b'{' {
                        // Onigmo needs a closing brace to report a bad property.
                        for byte in input.by_ref().take_while(|byte| !matches!(*byte, b'}' | 0)) {
                            output.push(byte);
                        }
                        output.push(b'}');
                    }
                }
            }
            b'x' => {
                let digit = input.next().filter(u8::is_ascii_hexdigit).ok_or(PatternError::HexEscape)?;
                output.push(digit);
                *fixed_encoding = true;
            }
            _ => {}
        }
    }
    Ok(())
}

/// # Safety
///
/// The input is readable for `length` bytes, the disjoint output is writable
/// for at least `2 * length + 1` bytes, and both result pointers are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_prepare_regexp_pattern(
    input: *const u8, length: usize, output: *mut u8, output_length: *mut usize, fixed_encoding: *mut bool,
) -> PatternError {
    let input = unsafe { &*core::ptr::slice_from_raw_parts(input, length) };
    let mut prepared = PatternOutput(output);
    match prepare_pattern(input, &mut prepared, unsafe { &mut *fixed_encoding }) {
        Ok(()) => {
            unsafe { output_length.write((prepared.0 as usize).wrapping_sub(output as usize)) };
            PatternError::None
        }
        Err(error) => error,
    }
}

// Keep the size and alignment in sync with RegexpObject::m_data.
#[repr(C)]
struct RegexpState {
    compiled: *mut c_void,
    pattern: *const c_void,
    options: c_int,
}

const _: () = assert!(core::mem::size_of::<RegexpState>() == 24);
const _: () = assert!(core::mem::align_of::<RegexpState>() == 8);

impl Drop for RegexpState {
    fn drop(&mut self) {
        if !self.compiled.is_null() {
            unsafe { onig_free(self.compiled) };
        }
    }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_init_regexp(state: *mut RegexpState) {
    unsafe { state.write(RegexpState { compiled: null_mut(), pattern: core::ptr::null(), options: -1 }) };
}

/// # Safety
///
/// The caller supplies empty inline storage, transfers the compiled Onigmo
/// engine, and keeps the pattern live through the call.
#[no_mangle]
unsafe extern "C" fn nat_rust_commit_regexp(
    state: *mut RegexpState, compiled: *mut c_void, pattern: *const c_void, options: c_int,
) {
    unsafe { state.write(RegexpState { compiled, pattern, options }) };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_drop_regexp(state: *mut RegexpState) {
    unsafe { state.drop_in_place() };
}

#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_compiled(state: *const RegexpState) -> *mut c_void {
    unsafe { (*state).compiled }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_pattern(state: *const RegexpState) -> *const c_void {
    unsafe { (*state).pattern }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_options(state: *const RegexpState) -> c_int {
    unsafe { (*state).options }
}

/// # Safety
///
/// The visitor may trace the pattern in the live state and write the outcome.
#[no_mangle]
unsafe extern "C" fn nat_rust_trace_regexp(
    state: *const RegexpState, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let pattern = unsafe { (*state).pattern };
    let outcome = if pattern.is_null() {
        Ok(0)
    } else {
        let mut detail = 0;
        let status = unsafe { nat_rust_visit_cell(visitor, pattern, native_exception, &mut detail) };
        read_outcome(status, detail)
    };
    unsafe { write_outcome(outcome, payload) }
}

extern "C" {
    fn onig_free(compiled: *mut c_void);
    fn nat_rust_regexp_check_initialized(
        env: *mut c_void, pattern: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_regexp_match_input(
        env: *mut c_void, subject: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_check_string_encoding(
        env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_regexp_search(
        env: *mut c_void, pattern: Value, string: *mut c_void, offset: usize, reverse: bool,
        capture: bool, failed_search: *mut bool, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

pub(crate) fn match_at_byte_offset(
    env: *mut c_void, caller: *mut c_void, pattern: Value, string: *mut c_void,
    offset: usize, reverse: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let mut failed_search = false;
    let status = unsafe {
        nat_rust_regexp_search(env, pattern, string, offset, reverse, true, &mut failed_search, native_exception, &mut detail)
    };
    let result = read_value_outcome(status, detail);
    if let Ok(matched) = result {
        unsafe { nat_rust_env_set_last_match(caller, matched) };
    } else if failed_search {
        unsafe { nat_rust_env_set_last_match(caller, Value::NIL) };
    }
    result
}

/// # Safety
///
/// All handles refer to live native objects and both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_match_at_byte_offset(
    env: *mut c_void, caller: *mut c_void, pattern: Value, string: *mut c_void,
    offset: usize, reverse: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = match_at_byte_offset(env, caller, pattern, string, offset, reverse, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The native caller keeps the regexp, subject, environments, and optional
/// block alive across coercions, allocations, and any block call.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_match(
    env: *mut c_void, caller: *mut c_void, pattern: Value, subject: Value, position: Value,
    supplied: bool, predicate: bool, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe { nat_rust_regexp_check_initialized(env, pattern, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let index = if supplied { coerce_string_index(env, position, native_exception)? } else { 0 };
        let string = if subject.is_nil() {
            null_mut()
        } else {
            let status = unsafe { nat_rust_regexp_match_input(env, subject, native_exception, &mut detail) };
            read_value_outcome(status, detail)?.to_bits() as *mut c_void
        };
        let offset = if string.is_null() { None } else { regexp_start_byte(string, index, !predicate) };
        let Some(offset) = offset else {
            if predicate {
                return Ok(Value::from_bool(false));
            }
            unsafe { nat_rust_env_set_last_match(caller, Value::NIL) };
            return Ok(Value::NIL);
        };
        let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        if predicate {
            let status = unsafe {
                nat_rust_regexp_search(env, pattern, string, offset, false, false, null_mut(), native_exception, &mut detail)
            };
            return read_value_outcome(status, detail);
        }

        let result = match_at_byte_offset(env, caller, pattern, string, offset, false, native_exception)?;
        if !result.is_nil() && !block.is_null() {
            return unsafe { Block::new(env, block, native_exception) }.run(&[result]);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}
