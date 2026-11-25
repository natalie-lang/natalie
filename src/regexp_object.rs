use crate::{
    array_object::ArrayHandle,
    env::nat_rust_env_set_last_match, nat_rust_visit_cell, read_outcome, read_value_outcome,
    hash_object::{create_hash, store_pair},
    string_object::{coerce_string_index, regexp_start_byte}, write_outcome, write_value_outcome,
    Block, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
enum PatternError {
    AlreadyInitialized,
    Uninitialized,
    OutOfMemory,
    UnicodeList,
    UnicodeRange,
    UnicodeEscape,
    HexEscape,
    ShortEscape,
    BinarySource,
    BinaryUnicodeEscape,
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

struct PatternEncoding {
    fixed: bool,
    non_ascii_unicode: bool,
}

impl PatternEncoding {
    fn record_unicode(&mut self, character: char) {
        self.non_ascii_unicode |= !character.is_ascii();
        self.fixed |= !character.is_ascii();
    }
}

fn prepare_unicode_list(
    input: &mut impl Iterator<Item = u8>, output: &mut PatternOutput, encoding: &mut PatternEncoding,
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
        encoding.record_unicode(character);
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
    bytes: &[u8], output: &mut PatternOutput, encoding: &mut PatternEncoding,
) -> Result<(), PatternError> {
    let mut input = bytes.iter();
    while let Some(&byte) = input.next() {
        if byte != b'\\' {
            encoding.fixed |= !byte.is_ascii();
            output.push(byte);
            continue;
        }
        let escape = *input.next().ok_or(PatternError::ShortEscape)?;
        if escape == b'u' {
            let first = *input.next().ok_or(PatternError::UnicodeEscape)?;
            if first == b'{' {
                prepare_unicode_list(&mut input.by_ref().copied(), output, encoding)?;
                continue;
            }
            let mut codepoint = hex_digit(first).ok_or(PatternError::UnicodeEscape)?;
            output.push(b'\\');
            output.push(b'u');
            output.push(first);
            let mut remaining = 3u8;
            while remaining != 0 {
                let digit = *input.next().ok_or(PatternError::UnicodeEscape)?;
                codepoint = (codepoint << 4) | hex_digit(digit).ok_or(PatternError::UnicodeEscape)?;
                output.push(digit);
                remaining = remaining.wrapping_sub(1);
            }
            encoding.record_unicode(char::from_u32(codepoint).ok_or(PatternError::UnicodeRange)?);
            continue;
        }

        output.push(b'\\');
        output.push(escape);
        match escape {
            b'p' => {
                encoding.fixed = true;
                if let Some(&byte) = input.next() {
                    output.push(byte);
                    if byte == b'{' {
                        // Onigmo needs a closing brace to report a bad property.
                        for byte in input.by_ref().copied().take_while(|byte| !matches!(*byte, b'}' | 0)) {
                            output.push(byte);
                        }
                        output.push(b'}');
                    }
                }
            }
            b'x' => {
                let first = *input.next().ok_or(PatternError::HexEscape)?;
                let mut byte = hex_digit(first).ok_or(PatternError::HexEscape)?;
                output.push(first);
                if let Some(&second) = input.clone().next() {
                    if let Some(digit) = hex_digit(second) {
                        input.next();
                        output.push(second);
                        byte = (byte << 4) | digit;
                    }
                }
                encoding.fixed |= byte > 0x7f;
            }
            _ => {}
        }
    }
    Ok(())
}

struct PatternBuffer {
    start: *mut u8,
    end: *const u8,
}

impl PatternBuffer {
    fn prepare(input: &[u8], encoding: &mut PatternEncoding) -> Result<Self, PatternError> {
        // A one-digit codepoint and its delimiter can expand to a four-byte
        // hex escape. Reserve one more byte for an unclosed property.
        let capacity = input.len().checked_mul(2).and_then(|size| size.checked_add(1))
            .ok_or(PatternError::OutOfMemory)?;
        let bytes = unsafe { malloc(capacity) }.cast::<u8>();
        if bytes.is_null() {
            return Err(PatternError::OutOfMemory);
        }
        let mut buffer = Self { start: bytes, end: bytes };
        let mut output = PatternOutput(bytes);
        prepare_pattern(input, &mut output, encoding)?;
        buffer.end = output.0;
        Ok(buffer)
    }
}

impl Drop for PatternBuffer {
    fn drop(&mut self) {
        unsafe { free(self.start.cast()) };
    }
}

// Keep these bits in sync with RegexOpts in regexp_object.hpp.
const FIXED_ENCODING: c_int = 16;
const NO_ENCODING: c_int = 32;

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
/// The caller provides initialized inline storage and keeps the source and
/// environment live. Any failure leaves the original state intact.
#[no_mangle]
unsafe extern "C" fn nat_rust_compile_regexp(
    state: *mut RegexpState, env: *mut c_void, pattern: *mut c_void, mut options: c_int,
    explicit_encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !unsafe { (*state).compiled }.is_null() {
            return pattern_error(env, pattern, PatternError::AlreadyInitialized, native_exception);
        }
        let mut detail = 0;
        let mut pattern = snapshot_pattern(pattern, null_mut(), native_exception)?;
        let length = unsafe { nat_rust_string_length(pattern) };
        let mut pattern_encoding = PatternEncoding { fixed: options & FIXED_ENCODING != 0, non_ascii_unicode: false };
        let prepared = {
            let input = unsafe { &*core::ptr::slice_from_raw_parts(nat_rust_string_bytes(pattern), length) };
            PatternBuffer::prepare(input, &mut pattern_encoding)
        }.or_else(|error| pattern_error(env, pattern, error, native_exception))?;

        let no_encoding = options & NO_ENCODING != 0;
        let source_encoding = unsafe { nat_rust_string_encoding(pattern) };
        if no_encoding {
            let binary = unsafe { nat_rust_regexp_ascii_encoding(true) };
            if !unsafe { nat_rust_regexp_pattern_is_ascii(pattern) } {
                if source_encoding != binary {
                    return pattern_error(env, pattern, PatternError::BinarySource, native_exception);
                }
                pattern_encoding.fixed = true;
            }
            if pattern_encoding.non_ascii_unicode {
                return pattern_error(env, pattern, PatternError::BinaryUnicodeEscape, native_exception);
            }
            let encoding = if pattern_encoding.fixed { binary } else { unsafe { nat_rust_regexp_ascii_encoding(false) } };
            if source_encoding != encoding {
                pattern = snapshot_pattern(pattern, encoding, native_exception)?;
            }
        }
        if pattern_encoding.fixed {
            options |= FIXED_ENCODING;
        }
        let engine_options = options & !(FIXED_ENCODING | NO_ENCODING);
        let encoding = if !explicit_encoding.is_null() {
            explicit_encoding
        } else if !no_encoding && (pattern_encoding.fixed || !unsafe { nat_rust_regexp_pattern_is_ascii(pattern) }) {
            source_encoding
        } else {
            null_mut()
        };

        let status = unsafe {
            nat_rust_onig_compile_regexp(env, pattern, prepared.start, prepared.end, engine_options, encoding, native_exception, &mut detail)
        };
        let compiled = read_outcome(status, detail)? as *mut c_void;
        unsafe { state.write(RegexpState { compiled, pattern, options }) };
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

fn snapshot_pattern(
    pattern: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_snapshot(pattern, encoding, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? as *mut c_void)
}

fn pattern_error<T>(
    env: *mut c_void, pattern: *mut c_void, error: PatternError, native_exception: *mut c_void,
) -> RubyResult<T> {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_pattern_error(env, pattern, error, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    // The native error adapter always raises.
    unsafe { abort() }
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

struct CaptureTable {
    env: *mut c_void,
    destination: Value,
    encoding: *mut c_void,
    grouped: bool,
    native_exception: *mut c_void,
    outcome: RubyResult<u64>,
}

fn push_capture(array: Value, value: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_array_element(array, value, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

unsafe extern "C" fn collect_capture_name(
    name: *const u8, end: *const u8, count: c_int, groups: *const c_int, _regexp: *mut c_void, data: *mut c_void,
) -> c_int {
    let table = unsafe { &mut *data.cast::<CaptureTable>() };
    table.outcome = (|| {
        let mut detail = 0;
        let length = (end as usize).wrapping_sub(name as usize);
        let status = unsafe {
            nat_rust_regexp_capture_name(name, length, table.encoding, table.native_exception, &mut detail)
        };
        let name = read_value_outcome(status, detail)?;
        if table.grouped {
            let (_, indices) = ArrayHandle::create(count as usize, table.native_exception)?;
            let groups = unsafe { &*core::ptr::slice_from_raw_parts(groups, count as usize) };
            for &group in groups {
                push_capture(indices, Value::from_fixnum(i64::from(group)), table.native_exception)?;
            }
            store_pair(table.env, table.destination, name, indices, table.native_exception)?;
        } else {
            push_capture(table.destination, name, table.native_exception)?;
        }
        Ok(0)
    })();
    if table.outcome.is_ok() { 0 } else { 1 }
}

/// # Safety
///
/// The state belongs to the live regexp owner, the environment is valid,
/// and both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_captures(
    env: *mut c_void, owner: *const c_void, state: *const RegexpState, grouped: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let compiled = unsafe { (*state).compiled };
        if compiled.is_null() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception);
        }
        let (destination, encoding) = if grouped {
            (create_hash(native_exception)?, unsafe { nat_rust_regexp_ascii_encoding(true) })
        } else {
            let count = unsafe { onig_number_of_names(compiled) } as usize;
            let (_, names) = ArrayHandle::create(count, native_exception)?;
            (names, unsafe { nat_rust_regexp_capture_encoding(owner) })
        };
        let mut table = CaptureTable { env, destination, encoding, grouped, native_exception, outcome: Ok(0) };
        unsafe { onig_foreach_name(compiled, collect_capture_name, (&mut table as *mut CaptureTable).cast()) };
        table.outcome?;
        Ok(destination)
    })();
    // Onigmo lends pointers into the compiled object while callbacks allocate.
    core::hint::black_box(owner);
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn abort() -> !;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn onig_free(compiled: *mut c_void);
    fn onig_number_of_names(compiled: *const c_void) -> c_int;
    fn onig_foreach_name(
        compiled: *mut c_void,
        visitor: unsafe extern "C" fn(*const u8, *const u8, c_int, *const c_int, *mut c_void, *mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_int;
    fn nat_rust_regexp_capture_encoding(owner: *const c_void) -> *mut c_void;
    fn nat_rust_regexp_capture_name(
        bytes: *const u8, length: usize, encoding: *mut c_void,
        native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_collect_array_element(
        array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn nat_rust_string_encoding(string: *mut c_void) -> *mut c_void;
    fn nat_rust_regexp_snapshot(
        pattern: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_regexp_pattern_is_ascii(pattern: *mut c_void) -> bool;
    fn nat_rust_regexp_ascii_encoding(binary: bool) -> *mut c_void;
    fn nat_rust_regexp_pattern_error(
        env: *mut c_void, pattern: *mut c_void, error: PatternError, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_onig_compile_regexp(
        env: *mut c_void, pattern: *mut c_void, start: *const u8, end: *const u8, options: c_int,
        encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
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
