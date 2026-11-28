use crate::{
    args::nat_rust_argument_value,
    array_object::ArrayHandle,
    env::{nat_rust_env_last_match, nat_rust_env_set_last_match}, nat_rust_visit_cell, read_outcome, read_value_outcome,
    hash_object::{create_hash, store_pair},
    match_data_object::{first_capture_begin, lookup_capture},
    object::nat_rust_value_is_frozen,
    string_object::{coerce_string_index, hex_digit, regexp_start_byte, write_utf8_character}, write_outcome, write_value_outcome,
    value::{coerce_value, ValueConversion},
    Block, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_uint, c_void};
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
        // The caller reserves room for the largest encoding of its output.
        unsafe {
            self.0.write(byte);
            self.0 = self.0.add(1);
        }
    }

    fn append(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.push(byte);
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

        let width = unsafe { write_utf8_character(character, self.0) };
        self.0 = unsafe { self.0.add(width) };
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
    fn new(length: usize, factor: usize, extra: usize) -> Result<Self, PatternError> {
        let capacity = length.checked_mul(factor).and_then(|size| size.checked_add(extra))
            .ok_or(PatternError::OutOfMemory)?;
        let bytes = unsafe { malloc(capacity) }.cast::<u8>();
        if bytes.is_null() {
            return Err(PatternError::OutOfMemory);
        }
        Ok(Self { start: bytes, end: bytes })
    }

    fn prepare(input: &[u8], encoding: &mut PatternEncoding) -> Result<Self, PatternError> {
        // A one-digit codepoint and its delimiter can expand to a four-byte
        // hex escape. Reserve one more byte for an unclosed property.
        let mut buffer = Self::new(input.len(), 2, 1)?;
        let mut output = PatternOutput(buffer.start);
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
const IGNORE_CASE: c_int = 1;
const EXTENDED: c_int = 2;
const MULTILINE: c_int = 4;
const FIXED_ENCODING: c_int = 16;
const NO_ENCODING: c_int = 32;
const DISPLAYED_OPTIONS: c_int = IGNORE_CASE | EXTENDED | MULTILINE;
const RUBY_OPTIONS: c_int = DISPLAYED_OPTIONS | FIXED_ENCODING | NO_ENCODING;
const OPTION_LETTERS: [(c_int, u8); 3] = [(MULTILINE, b'm'), (IGNORE_CASE, b'i'), (EXTENDED, b'x')];

// Keep the size and alignment in sync with RegexpObject::m_data.
#[repr(C)]
struct RegexpState {
    compiled: *mut c_void,
    pattern: *const c_void,
    options: c_int,
}

const _: () = assert!(core::mem::size_of::<RegexpState>() == 24);
const _: () = assert!(core::mem::align_of::<RegexpState>() == 8);

impl RegexpState {
    fn empty() -> Self {
        Self { compiled: null_mut(), pattern: core::ptr::null(), options: -1 }
    }

    fn has_fixed_encoding(&self) -> bool {
        !self.compiled.is_null() && self.options & FIXED_ENCODING != 0
    }
}

impl Drop for RegexpState {
    fn drop(&mut self) {
        if !self.compiled.is_null() {
            unsafe { onig_free(self.compiled) };
        }
    }
}

#[no_mangle]
unsafe extern "C" fn nat_rust_init_regexp(state: *mut RegexpState) {
    unsafe { state.write(RegexpState::empty()) };
}

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
enum OptionError {
    Unknown,
    NullByte,
    IntegerRange,
}

fn option_error<T>(
    env: *mut c_void, option: Value, error: OptionError, native_exception: *mut c_void,
) -> RubyResult<T> {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_option_error(env, option, error, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    unsafe { abort() }
}

fn warn_on_options(
    env: *mut c_void, option: Value, ignored: bool, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_option_warning(env, option, ignored, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn initialization_options(env: *mut c_void, option: Value, native_exception: *mut c_void) -> RubyResult<c_int> {
    if let Some(number) = option.as_fixnum() {
        return match c_int::try_from(number) {
            Ok(flags) => Ok(flags & RUBY_OPTIONS),
            Err(_) => option_error(env, option, OptionError::IntegerRange, native_exception),
        };
    }
    if unsafe { crate::object::is_string(option) } {
        let string = option.to_bits() as *mut c_void;
        let length = unsafe { crate::string_object::string_length_at(string) };
        let bytes = unsafe { &*core::ptr::slice_from_raw_parts(crate::string_object::string_bytes_address(string), length) };
        if bytes.iter().any(|&byte| byte == 0) {
            return option_error(env, option, OptionError::NullByte, native_exception);
        }
        let mut flags = 0;
        for &byte in bytes {
            flags |= match byte {
                b'i' => IGNORE_CASE,
                b'm' => MULTILINE,
                b'x' => EXTENDED,
                _ => return option_error(env, option, OptionError::Unknown, native_exception),
            };
        }
        return Ok(flags);
    }
    if !option.is_truthy() {
        return Ok(0);
    }
    if !option.is_true() {
        warn_on_options(env, option, false, native_exception)?;
    }
    Ok(IGNORE_CASE)
}

fn check_mutable(env: *mut c_void, regexp: Value, native_exception: *mut c_void) -> RubyResult<()> {
    if !unsafe { nat_rust_value_is_frozen(regexp) } {
        return Ok(());
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_assert_mutable(env, regexp, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn copy_inputs(
    env: *mut c_void, regexp: Value, native_exception: *mut c_void,
) -> RubyResult<(*mut c_void, c_int, *mut c_void)> {
    check_initialized(env, regexp, native_exception)?;
    let owner = regexp.to_bits() as *const c_void;
    let state = unsafe { regexp_state_address(owner) };
    let (pattern, flags) = unsafe { ((*state).pattern.cast_mut(), (*state).options) };
    let encoding = regexp_encoding(unsafe { &*state });
    // Retain the original preparation encoding for searches that recompile
    // an unfixed pattern against a different subject encoding.
    Ok((pattern, flags, encoding))
}

/// # Safety
///
/// The destination has empty inline storage and the source stays live.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_regexp(
    state: *mut RegexpState, env: *mut c_void, source: *const c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let (pattern, options, encoding) = match copy_inputs(env, Value::from_bits(source as u64), native_exception) {
        Ok(inputs) => inputs,
        Err(error) => return unsafe { write_outcome(Err(error), payload) },
    };
    unsafe { nat_rust_compile_regexp(state, env, pattern, options, encoding, native_exception, payload) }
}

/// # Safety
///
/// The destination, source, options, and environment stay live during
/// coercion. The destination supplies initialized inline storage.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_initialize(
    state: *mut RegexpState, env: *mut c_void, regexp: Value, source: Value, option: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        check_mutable(env, regexp, native_exception)?;
        if !unsafe { (*state).compiled }.is_null() {
            return pattern_error(env, null_mut(), PatternError::AlreadyInitialized, native_exception);
        }
        let mut detail = 0;
        let (pattern, options, encoding) = if unsafe { crate::object::is_regexp(source) } {
            if !option.is_nil() {
                warn_on_options(env, option, true, native_exception)?;
            }
            copy_inputs(env, source, native_exception)?
        } else {
            let options = initialization_options(env, option, native_exception)?;
            let pattern = coerce_value(env, source, ValueConversion::String, native_exception)?;
            (pattern.to_bits() as *mut c_void, options, null_mut())
        };
        // Option warnings and coercion can freeze or initialize the receiver.
        check_mutable(env, regexp, native_exception)?;
        let status = unsafe { nat_rust_compile_regexp(state, env, pattern, options, encoding, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        Ok(regexp)
    })();
    unsafe { write_value_outcome(outcome, payload) }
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
        let length = unsafe { crate::string_object::string_length_at(pattern) };
        let mut pattern_encoding = PatternEncoding { fixed: options & FIXED_ENCODING != 0, non_ascii_unicode: false };
        let prepared = {
            let input = unsafe { &*core::ptr::slice_from_raw_parts(crate::string_object::string_bytes_address(pattern), length) };
            PatternBuffer::prepare(input, &mut pattern_encoding)
        }.or_else(|error| pattern_error(env, pattern, error, native_exception))?;

        let no_encoding = options & NO_ENCODING != 0;
        let source_encoding = unsafe { crate::string_object::string_encoding(pattern) };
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
unsafe extern "C" fn nat_rust_regexp_options(state: *const RegexpState) -> c_int {
    unsafe { (*state).options }
}

/// # Safety
///
/// The state and environment refer to live native objects.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_read_options(
    env: *mut c_void, state: *const RegexpState, casefold: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let state = unsafe { &*state };
    let outcome = if state.compiled.is_null() {
        pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception)
    } else if casefold {
        Ok(u64::from(state.options & IGNORE_CASE != 0))
    } else {
        Ok(state.options as u64)
    };
    unsafe { write_outcome(outcome, payload) }
}

/// # Safety
///
/// Both environments and the optional key stay live through capture lookup.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_last_match(
    env: *mut c_void, caller: *mut c_void, key: Value, supplied: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let matched = unsafe { nat_rust_env_last_match(caller, null_mut()) };
    let outcome = if supplied && !matched.is_nil() {
        lookup_capture(env, matched, key, native_exception)
    } else {
        Ok(matched)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

fn regexp_encoding(state: &RegexpState) -> *mut c_void {
    if state.compiled.is_null() {
        return unsafe { nat_rust_regexp_ascii_encoding(true) };
    }
    let encoding = crate::onigmo::nat_rust_onig_to_ruby_encoding(unsafe { onig_get_encoding(state.compiled) }.cast());
    if state.has_fixed_encoding() && encoding == unsafe { nat_rust_regexp_ascii_encoding(false) } {
        // Onigmo uses its single-byte ASCII engine for binary regexps.
        let binary = unsafe { nat_rust_regexp_ascii_encoding(true) };
        if unsafe { crate::string_object::string_encoding(state.pattern.cast_mut()) } == binary {
            return binary;
        }
    }
    encoding
}

/// # Safety
///
/// The state belongs to a live regexp.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_encoding(state: *const RegexpState) -> *mut c_void {
    regexp_encoding(unsafe { &*state })
}

/// # Safety
///
/// The state belongs to a live regexp.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_fixed_encoding(state: *const RegexpState) -> bool {
    unsafe { (*state).has_fixed_encoding() }
}

/// # Safety
///
/// The owner and state refer to the same live regexp, and the environment
/// and outcome slots are valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_source(
    env: *mut c_void, owner: *const c_void, state: *const RegexpState,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let state = unsafe { &*state };
        if state.compiled.is_null() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception);
        }
        let pattern = state.pattern.cast_mut();
        let encoding = regexp_encoding(state);
        let mut detail = 0;
        let status = unsafe {
            nat_rust_regexp_text(
                crate::string_object::string_bytes_address(pattern), crate::string_object::string_length_at(pattern), encoding, native_exception, &mut detail,
            )
        };
        // The frozen pattern owns the bytes until the new String has copied them.
        core::hint::black_box(owner);
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The owners and both inline states refer to live regexps.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_equal(
    left: *const c_void, left_state: *const RegexpState, right: *const c_void, right_state: *const RegexpState,
) -> bool {
    if left == right {
        return true;
    }
    let (left_state, right_state) = unsafe { (&*left_state, &*right_state) };
    if left_state.pattern.is_null() || right_state.pattern.is_null() {
        return false;
    }
    // Encoding and all Ruby options except /n participate in equality.
    if (left_state.options ^ right_state.options) & !NO_ENCODING != 0
        || regexp_encoding(left_state) != regexp_encoding(right_state)
    {
        return false;
    }
    let left_pattern = left_state.pattern.cast_mut();
    let right_pattern = right_state.pattern.cast_mut();
    let length = unsafe { crate::string_object::string_length_at(left_pattern) };
    length == unsafe { crate::string_object::string_length_at(right_pattern) }
        && unsafe {
            memcmp(crate::string_object::string_bytes_address(left_pattern).cast(), crate::string_object::string_bytes_address(right_pattern).cast(), length) == 0
        }
}

/// # Safety
///
/// Both owners and states refer to live Regexp objects, and the environment
/// and outcome slots are valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_equal_checked(
    env: *mut c_void, left: *const c_void, left_state: *const RegexpState, right: *const c_void,
    right_state: *const RegexpState, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = if left == right {
        Ok(1)
    } else if unsafe { (*left_state).compiled.is_null() || (*right_state).compiled.is_null() } {
        pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception)
    } else {
        Ok(u64::from(unsafe { nat_rust_regexp_equal(left, left_state, right, right_state) }))
    };
    unsafe { write_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the Regexp and the environment live and supplies
/// writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_hash(
    env: *mut c_void, state: *const RegexpState, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let state = unsafe { &*state };
        if state.compiled.is_null() {
            return pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception);
        }
        let pattern = state.pattern.cast_mut();
        let length = unsafe { crate::string_object::string_length_at(pattern) };
        let bytes = unsafe { &*core::ptr::slice_from_raw_parts(crate::string_object::string_bytes_address(pattern), length) };
        let mut digest = 5381u32;
        for &byte in bytes {
            // Preserve the existing djb2 hash over native char values.
            digest = digest.wrapping_mul(33).wrapping_add(byte as c_char as u32);
        }
        let options = state.options & !(FIXED_ENCODING | NO_ENCODING);
        Ok(Value::from_fixnum(i64::from(digest.wrapping_add(options as u32))))
    })();
    unsafe { write_value_outcome(outcome, payload) }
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

enum CaptureDestination {
    Names(Value),
    Groups(Value),
    Labels(ArrayHandle),
}

struct CaptureTable {
    env: *mut c_void,
    destination: CaptureDestination,
    encoding: *mut c_void,
    native_exception: *mut c_void,
    outcome: RubyResult<()>,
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
            nat_rust_regexp_text(name, length, table.encoding, table.native_exception, &mut detail)
        };
        let name = read_value_outcome(status, detail)?;
        let groups = unsafe { &*core::ptr::slice_from_raw_parts(groups, count as usize) };
        match &table.destination {
            CaptureDestination::Groups(hash) => {
                let (_, indices) = ArrayHandle::create(groups.len(), table.native_exception)?;
                for &group in groups {
                    push_capture(indices, Value::from_fixnum(i64::from(group)), table.native_exception)?;
                }
                store_pair(table.env, *hash, name, indices, table.native_exception)
            }
            CaptureDestination::Labels(labels) => {
                let context = unsafe { Block::new(table.env, null_mut(), table.native_exception) };
                for &group in groups {
                    labels.store(&context, group as usize, name)?;
                }
                Ok(())
            }
            CaptureDestination::Names(names) => push_capture(*names, name, table.native_exception),
        }
    })();
    if table.outcome.is_ok() { 0 } else { 1 }
}

fn visit_capture_names(
    owner: *const c_void, compiled: *mut c_void, mut table: CaptureTable,
) -> RubyResult<()> {
    unsafe { onig_foreach_name(compiled, collect_capture_name, (&mut table as *mut CaptureTable).cast()) };
    // Onigmo lends pointers into the compiled object while callbacks allocate.
    core::hint::black_box(owner);
    table.outcome
}

pub(crate) fn capture_labels(
    env: *mut c_void, regexp: Value, count: usize, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if regexp.is_nil() {
        return Ok(Value::NIL);
    }
    let owner = regexp.to_bits() as *const c_void;
    let state = unsafe { &*regexp_state_address(owner) };
    if state.compiled.is_null() || unsafe { onig_number_of_names(state.compiled) } == 0 {
        return Ok(Value::NIL);
    }
    let (labels, result) = ArrayHandle::create(count, native_exception)?;
    let table = CaptureTable {
        env, destination: CaptureDestination::Labels(labels), encoding: regexp_encoding(state),
        native_exception, outcome: Ok(()),
    };
    visit_capture_names(owner, state.compiled, table)?;
    Ok(result)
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
        let (result, destination, encoding) = if grouped {
            let hash = create_hash(native_exception)?;
            (hash, CaptureDestination::Groups(hash), unsafe { nat_rust_regexp_ascii_encoding(true) })
        } else {
            let count = unsafe { onig_number_of_names(compiled) } as usize;
            let (_, names) = ArrayHandle::create(count, native_exception)?;
            (names, CaptureDestination::Names(names), regexp_encoding(unsafe { &*state }))
        };
        let table = CaptureTable { env, destination, encoding, native_exception, outcome: Ok(()) };
        visit_capture_names(owner, compiled, table)?;
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn finish_text(output: &PatternBuffer, end: *const u8, encoding: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let length = (end as usize).wrapping_sub(output.start as usize);
    let status = unsafe { nat_rust_regexp_text(output.start, length, encoding, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn try_convert(env: *mut c_void, argument: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::is_regexp(argument) } {
        return Ok(argument);
    }
    let mut detail = 0;
    let status = unsafe { regexp_conversion(env, argument, native_exception, &mut detail) };
    let converted = read_value_outcome(status, detail)?;
    if converted.is_nil() || unsafe { crate::object::is_regexp(converted) } {
        return Ok(converted);
    }
    let status = unsafe { regexp_conversion_error(env, argument, converted, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The argument and environment stay live across conversion.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_try_convert(
    env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(try_convert(env, argument, native_exception), payload) }
}

struct UnionEncoding {
    ascii_only: bool,
    fixed: *mut c_void,
    incompatible: *mut c_void,
}

fn union_encoding_error<T>(
    env: *mut c_void, left: *mut c_void, right: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<T> {
    let mut detail = 0;
    let status = unsafe { regexp_union_encoding_error(env, left, right, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    unsafe { abort() }
}

impl UnionEncoding {
    fn record(
        &mut self, env: *mut c_void, encoding: *mut c_void, ascii_compatible: bool, fixed: bool,
        native_exception: *mut c_void,
    ) -> RubyResult<()> {
        let selected = if !ascii_compatible {
            &mut self.incompatible
        } else if fixed {
            &mut self.fixed
        } else {
            self.ascii_only = true;
            return Ok(());
        };
        if !selected.is_null() && *selected != encoding {
            return union_encoding_error(env, *selected, encoding, native_exception);
        }
        *selected = encoding;
        Ok(())
    }

    fn resolve(&self, env: *mut c_void, native_exception: *mut c_void) -> RubyResult<(*mut c_void, c_int)> {
        if !self.incompatible.is_null() {
            if !self.fixed.is_null() || self.ascii_only {
                return union_encoding_error(env, self.incompatible, self.fixed, native_exception);
            }
            Ok((self.incompatible, FIXED_ENCODING))
        } else if !self.fixed.is_null() {
            Ok((self.fixed, 0))
        } else {
            Ok((unsafe { nat_rust_regexp_ascii_encoding(false) }, 0))
        }
    }
}

fn union_part(
    env: *mut c_void, argument: Value, regexp: Value, native_exception: *mut c_void,
) -> RubyResult<(Value, *mut c_void, bool)> {
    let mut detail = 0;
    if regexp.is_nil() {
        let status = unsafe { nat_rust_regexp_quote(env, argument, native_exception, &mut detail) };
        let text = read_value_outcome(status, detail)?;
        let string = text.to_bits() as *mut c_void;
        return Ok((text, unsafe { crate::string_object::string_encoding(string) }, !unsafe { nat_rust_regexp_pattern_is_ascii(string) }));
    }
    check_initialized(env, regexp, native_exception)?;
    let owner = regexp.to_bits() as *const c_void;
    let state = unsafe { regexp_state_address(owner) };
    let encoding = regexp_encoding(unsafe { &*state });
    let fixed = unsafe { (*state).options & FIXED_ENCODING != 0 };
    let status = unsafe { nat_rust_render_regexp(env, state, encoding, false, native_exception, &mut detail) };
    core::hint::black_box(regexp);
    Ok((read_value_outcome(status, detail)?, encoding, fixed))
}

/// # Safety
///
/// The caller keeps the environment and argument frame live through all
/// conversions and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_regexp_union(
    env: *mut c_void, args: *const c_void, count: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let array = if count == 1 {
            let argument = unsafe { nat_rust_argument_value(args, 0) };
            let status = unsafe { nat_rust_regexp_union_array(env, argument, native_exception, &mut detail) };
            read_value_outcome(status, detail)?
        } else {
            Value::NIL
        };
        let items = ArrayHandle::from_value(array);
        let count = items.as_ref().map_or(count, ArrayHandle::len);
        let ascii = unsafe { nat_rust_regexp_ascii_encoding(false) };
        let initial = if count == 0 { b"(?!)".as_slice() } else { b"".as_slice() };
        let status = unsafe { nat_rust_regexp_text(initial.as_ptr(), initial.len(), ascii, native_exception, &mut detail) };
        let source = read_value_outcome(status, detail)?;
        let mut encodings = UnionEncoding { ascii_only: false, fixed: null_mut(), incompatible: null_mut() };
        let mut index = 0;
        while index < count {
            let argument = match &items {
                Some(array) => array.get(index).unwrap_or(Value::NIL),
                None => unsafe { nat_rust_argument_value(args, index) },
            };
            let regexp = try_convert(env, argument, native_exception)?;
            if count == 1 && !regexp.is_nil() {
                return Ok(regexp);
            }
            let (part, encoding, fixed) = union_part(env, argument, regexp, native_exception)?;
            let ascii_compatible = unsafe { nat_rust_regexp_ascii_compatible(encoding) };
            encodings.record(env, encoding, ascii_compatible, fixed, native_exception)?;
            let separator = if index == 0 { null_mut() } else if ascii_compatible { ascii } else { encoding };
            let status = unsafe { nat_rust_regexp_union_append(source, part, separator, native_exception, &mut detail) };
            read_outcome(status, detail)?;
            index = index.wrapping_add(1);
        }
        core::hint::black_box(array);
        let (encoding, options) = encodings.resolve(env, native_exception)?;
        let status = unsafe { nat_rust_regexp_union_compile(env, source, encoding, options, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn append_encoded_ascii(
    output: &mut PatternOutput, bytes: &[u8], encoding: *mut c_void, capacity: usize, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_regexp_encode_ascii(bytes.as_ptr(), bytes.len(), encoding, output.0, capacity, native_exception, &mut detail)
    };
    let written = read_outcome(status, detail)? as usize;
    output.0 = unsafe { output.0.add(written) };
    Ok(())
}

fn quote_escape(byte: u8) -> Option<u8> {
    match byte {
        b'\\' | b'*' | b'?' | b'{' | b'}' | b'.' | b'+' | b'^' | b'$' | b'[' | b']' |
        b'(' | b')' | b'-' | b' ' | b'#' | b'|' => Some(byte),
        b'\n' => Some(b'n'),
        b'\r' => Some(b'r'),
        b'\x0c' => Some(b'f'),
        b'\t' => Some(b't'),
        b'\x0b' => Some(b'v'),
        _ => None,
    }
}

/// # Safety
///
/// The caller keeps the argument and environment live and supplies writable outcomes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_regexp_quote(
    env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe { nat_rust_regexp_match_input(env, argument, native_exception, &mut detail) };
        let string = read_outcome(status, detail)? as *mut c_void;
        let length = unsafe { crate::string_object::string_length_at(string) };
        let buffer = PatternBuffer::new(length, 2, 1)
            .or_else(|error| pattern_error(env, string, error, native_exception))?;
        let mut output = PatternOutput(buffer.start);
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        let ascii_bytes = unsafe { nat_rust_regexp_quote_uses_ascii_bytes(encoding) };
        let mut offset = 0;
        while offset < length {
            let start = offset;
            let bytes = unsafe { crate::string_object::string_bytes_address(string).add(start) };
            let first = unsafe { bytes.read() };
            let character = if ascii_bytes && first.is_ascii() {
                offset = offset.wrapping_add(1);
                c_int::from(first)
            } else {
                unsafe { nat_rust_regexp_quote_character(string, &mut offset) }
            };
            let width = offset.wrapping_sub(start);
            if let Some(escaped) = u8::try_from(character).ok().and_then(quote_escape) {
                let pair = [b'\\', escaped];
                if ascii_bytes {
                    output.append(&pair);
                } else {
                    append_encoded_ascii(&mut output, &pair, encoding, width.wrapping_mul(2), native_exception)?;
                }
            } else {
                output.append(unsafe { &*core::ptr::slice_from_raw_parts(bytes, width) });
            }
        }
        let encoding = if unsafe { nat_rust_regexp_pattern_is_ascii(string) } {
            unsafe { nat_rust_regexp_ascii_encoding(false) }
        } else {
            encoding
        };
        finish_text(&buffer, output.0, encoding, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn option_prefix(bytes: &[u8], mut options: c_int) -> Option<(c_int, &[u8], bool)> {
    let [b'(', b'?', rest @ ..] = bytes else { return None };
    let mut remaining = rest;
    let mut enabled = true;
    let mut seen = false;
    while let [letter, rest @ ..] = remaining {
        remaining = rest;
        let flag = match letter {
            b'm' => MULTILINE,
            b'i' => IGNORE_CASE,
            b'x' => EXTENDED,
            b'-' if enabled => {
                enabled = false;
                continue;
            }
            b')' if seen => return Some((options, remaining, false)),
            b':' => return Some((options, remaining, true)),
            _ => return None,
        };
        seen = true;
        if enabled {
            options |= flag;
        } else {
            options &= !flag;
        }
    }
    None
}

fn normalized_options(mut pattern: &[u8], compiled: *mut c_void, mut options: c_int) -> (c_int, &[u8]) {
    while let Some((candidate, rest, scoped)) = option_prefix(pattern, options) {
        if scoped {
            if let [inner @ .., b')'] = rest {
                // A group cannot end before the last byte unless another
                // closing parenthesis occurs in the candidate body.
                if !inner.iter().any(|&byte| byte == b')') {
                    return (candidate, inner);
                }
                let mut encoding = PatternEncoding { fixed: false, non_ascii_unicode: false };
                if let Ok(prepared) = PatternBuffer::prepare(inner, &mut encoding) {
                    // Onigmo checks that the inner expression stands on its own,
                    // including escaped delimiters, classes, and comments.
                    if unsafe { nat_rust_regexp_valid_group(compiled, prepared.start, prepared.end, candidate & DISPLAYED_OPTIONS) } {
                        return (candidate, inner);
                    }
                }
            }
            break;
        }
        options = candidate;
        pattern = rest;
    }
    (options, pattern)
}

fn append_pattern(output: &mut PatternOutput, mut bytes: &[u8], escape_high_bytes: bool) {
    while let [byte, rest @ ..] = bytes {
        bytes = rest;
        match *byte {
            b'\\' => {
                output.push(b'\\');
                if let [escaped, rest @ ..] = bytes {
                    output.push(*escaped);
                    bytes = rest;
                }
            }
            b'/' => output.append(b"\\/"),
            byte if (byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c'))
                || byte == 0x7f || (escape_high_bytes && !byte.is_ascii()) => {
                let digit = |value: u8| {
                    if value < 10 { b'0'.wrapping_add(value) } else { b'A'.wrapping_add(value.wrapping_sub(10)) }
                };
                output.append(&[b'\\', b'x', digit(byte >> 4), digit(byte & 15)]);
            }
            byte => output.push(byte),
        }
    }
}

fn append_options(output: &mut PatternOutput, options: c_int, enabled: bool) {
    for &(flag, letter) in &OPTION_LETTERS {
        if (options & flag != 0) == enabled {
            output.push(letter);
        }
    }
}

/// # Safety
///
/// The caller supplies an initialized regexp that owns its frozen pattern
/// and keeps it live while rendering. Both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_render_regexp(
    env: *mut c_void, state: *const RegexpState, encoding: *mut c_void, inspect: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let (pattern, compiled, options) = unsafe { ((*state).pattern, (*state).compiled, (*state).options) };
        let pattern = pattern.cast_mut();
        let length = unsafe { crate::string_object::string_length_at(pattern) };
        let buffer = PatternBuffer::new(length, 4, 32)
            .or_else(|error| pattern_error(env, pattern, error, native_exception))?;
        let bytes = unsafe { &*core::ptr::slice_from_raw_parts(crate::string_object::string_bytes_address(pattern), length) };
        let ascii_compatible = unsafe { nat_rust_regexp_ascii_compatible(encoding) };
        let mut output = PatternOutput(buffer.start);
        if inspect {
            output.push(b'/');
            if ascii_compatible {
                let binary = unsafe { nat_rust_regexp_ascii_encoding(true) };
                append_pattern(&mut output, bytes, encoding == binary);
            } else {
                output.append(bytes);
            }
            output.push(b'/');
            append_options(&mut output, options, true);
            if options & NO_ENCODING != 0 { output.push(b'n'); }
        } else {
            let (options, pattern) = if ascii_compatible { normalized_options(bytes, compiled, options) } else { (options, bytes) };
            let mut prefix_bytes = [0; 7];
            let mut prefix = PatternOutput(prefix_bytes.as_mut_ptr());
            prefix.append(b"(?");
            append_options(&mut prefix, options, true);
            if options & DISPLAYED_OPTIONS != DISPLAYED_OPTIONS {
                prefix.push(b'-');
                append_options(&mut prefix, options, false);
            }
            prefix.push(b':');
            let prefix_length = (prefix.0 as usize).wrapping_sub(prefix_bytes.as_ptr() as usize);
            let prefix = unsafe { &*core::ptr::slice_from_raw_parts(prefix_bytes.as_ptr(), prefix_length) };
            if ascii_compatible {
                output.append(prefix);
                append_pattern(&mut output, pattern, false);
                output.push(b')');
            } else {
                append_encoded_ascii(&mut output, prefix, encoding, 28, native_exception)?;
                output.append(pattern);
                append_encoded_ascii(&mut output, b")", encoding, 4, native_exception)?;
            }
        }
        let encoding = if inspect && !ascii_compatible { unsafe { nat_rust_regexp_ascii_encoding(false) } } else { encoding };
        finish_text(&buffer, output.0, encoding, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep the mismatch code in sync with onigmo.h.
const MISMATCH: isize = -1;

enum SearchDirection {
    Forward,
    Reverse,
    Anchored,
}

impl SearchDirection {
    fn from_reverse(reverse: bool) -> Self {
        if reverse { Self::Reverse } else { Self::Forward }
    }
}

fn search_region(
    env: *mut c_void, owner: *const c_void, state: *const RegexpState, string: *mut c_void,
    offset: usize, region: *mut c_void, direction: SearchDirection, native_exception: *mut c_void,
) -> RubyResult<isize> {
    let (compiled, pattern, flags) = unsafe { ((*state).compiled, (*state).pattern, (*state).options) };
    if compiled.is_null() {
        return pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception);
    }
    let length = unsafe { crate::string_object::string_length_at(string) };
    if offset > length {
        return Ok(MISMATCH);
    }
    // Search a stable copy of the subject bytes. Onigmo retains pointers
    // into the input for the duration of the search.
    let subject = PatternBuffer::new(length, 1, 1)
        .or_else(|error| pattern_error(env, pattern.cast_mut(), error, native_exception))?;
    unsafe {
        memcpy(subject.start.cast(), crate::string_object::string_bytes_address(string).cast(), length);
        subject.start.add(length).write(0);
    }
    let mut temporary = RegexpState::empty();
    let compiled = if flags & FIXED_ENCODING == 0
        && unsafe { crate::string_object::string_encoding(string) != regexp_encoding(&*state) }
    {
        let mut detail = 0;
        let status = unsafe {
            nat_rust_compile_regexp(
                &mut temporary, env, pattern.cast_mut(), flags | FIXED_ENCODING,
                null_mut(), native_exception, &mut detail,
            )
        };
        read_outcome(status, detail)?;
        temporary.compiled
    } else {
        compiled
    };
    let bytes = subject.start.cast_const();
    let end = unsafe { bytes.add(length) };
    let start = unsafe { bytes.add(offset) };
    let result = unsafe {
        match direction {
            SearchDirection::Forward => onig_search(compiled, bytes, end, start, end, region, 0),
            SearchDirection::Reverse => onig_search(compiled, bytes, end, start, bytes, region, 0),
            SearchDirection::Anchored => onig_match(compiled, bytes, end, start, region, 0),
        }
    };
    core::hint::black_box(owner);
    Ok(result)
}

pub(crate) fn is_empty_pattern(env: *mut c_void, regexp: Value, native_exception: *mut c_void) -> RubyResult<bool> {
    check_initialized(env, regexp, native_exception)?;
    let state = unsafe { &*regexp_state_address(regexp.to_bits() as *const c_void) };
    Ok(unsafe { crate::string_object::string_length_at(state.pattern.cast_mut()) } == 0)
}

// The fixed prefix of OnigRegion. Builds with capture history have
// an additional field after the two capture arrays.
#[repr(C)]
struct RegionCaptures {
    allocated: c_int,
    count: c_int,
    starts: *const isize,
    ends: *const isize,
}

pub(crate) struct SearchRegion(*mut c_void);

impl SearchRegion {
    pub(crate) fn new(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<Self> {
        let region = unsafe { onig_region_new() };
        if region.is_null() {
            return pattern_error(env, null_mut(), PatternError::OutOfMemory, native_exception);
        }
        Ok(Self(region))
    }

    pub(crate) fn search(
        &mut self, env: *mut c_void, regexp: Value, string: *mut c_void, offset: usize, native_exception: *mut c_void,
    ) -> RubyResult<bool> {
        let owner = regexp.to_bits() as *const c_void;
        let state = unsafe { regexp_state_address(owner) };
        let result = search_region(env, owner, state, string, offset, self.0, SearchDirection::Forward, native_exception)?;
        if result < MISMATCH {
            let mut detail = 0;
            let status = unsafe { nat_rust_regexp_search_error(env, result, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        Ok(result != MISMATCH)
    }

    pub(crate) fn span(&self, index: usize) -> Option<(usize, usize)> {
        let captures = unsafe { &*self.0.cast::<RegionCaptures>() };
        if index >= captures.count as usize {
            return None;
        }
        let start = unsafe { *captures.starts.add(index) };
        if start < 0 {
            return None;
        }
        Some((start as usize, unsafe { *captures.ends.add(index) } as usize))
    }

    pub(crate) fn count(&self) -> usize {
        unsafe { (*self.0.cast::<RegionCaptures>()).count as usize }
    }
}

impl Drop for SearchRegion {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { onig_region_free(self.0, 1) };
        }
    }
}

fn search_match(
    env: *mut c_void, pattern: Value, string: *mut c_void, offset: usize, direction: SearchDirection,
    capture: bool, failed_search: &mut bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let owner = pattern.to_bits() as *mut c_void;
    let state = unsafe { regexp_state_address(owner) };
    let mut region = if capture { SearchRegion::new(env, native_exception)? } else { SearchRegion(null_mut()) };
    let search = search_region(env, owner, state, string, offset, region.0, direction, native_exception)?;
    if search == MISMATCH {
        return Ok(if capture { Value::NIL } else { Value::from_bool(false) });
    }
    let mut detail = 0;
    if search < 0 {
        *failed_search = true;
        let status = unsafe { nat_rust_regexp_search_error(env, search, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }
    if !capture {
        return Ok(Value::from_bool(true));
    }
    let status = unsafe { nat_rust_regexp_match_result(owner, string, region.0, native_exception, &mut detail) };
    let matched = read_value_outcome(status, detail)?;
    region.0 = null_mut(); // MatchData owns the region after successful construction.
    Ok(matched)
}

extern "C" {
    fn abort() -> !;
    fn malloc(size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn memcmp(left: *const c_void, right: *const c_void, length: usize) -> c_int;
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn onig_free(compiled: *mut c_void);
    fn onig_get_encoding(compiled: *const c_void) -> *const c_void;
    fn onig_search(
        regexp: *mut c_void, bytes: *const u8, end: *const u8, start: *const u8, range: *const u8,
        region: *mut c_void, options: c_uint,
    ) -> isize;
    fn onig_match(
        regexp: *mut c_void, bytes: *const u8, end: *const u8, start: *const u8, region: *mut c_void, options: c_uint,
    ) -> isize;
    fn onig_region_new() -> *mut c_void;
    fn onig_region_free(region: *mut c_void, free_self: c_int);
    fn onig_number_of_names(compiled: *const c_void) -> c_int;
    fn onig_foreach_name(
        compiled: *mut c_void,
        visitor: unsafe extern "C" fn(*const u8, *const u8, c_int, *const c_int, *mut c_void, *mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_int;
    fn nat_rust_collect_array_element(
        array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
    fn nat_rust_check_string_encoding(
        env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

#[repr(C)]
struct OnigErrorInfo {
    encoding: *const c_void,
    par: *mut u8,
    par_end: *mut u8,
}

const ONIG_MAX_ERROR_MESSAGE_LEN: usize = 90;

extern "C" {
    static OnigDefaultSyntax: *const c_void;
    fn onig_new(
        regexp: *mut *mut c_void, pattern: *const u8, pattern_end: *const u8, options: c_uint, encoding: *const c_void,
        syntax: *const c_void, error: *mut OnigErrorInfo,
    ) -> c_int;
    fn onig_error_code_to_str(message: *mut u8, code: isize, ...) -> c_int;
}

fn raise_message<T>(env: *mut c_void, class: &core::ffi::CStr, parts: &[crate::errors::Part], native_exception: *mut c_void) -> RubyResult<T> {
    crate::errors::raise(env, class, parts, native_exception)
}

fn string_pointer(value: Value) -> *mut c_void {
    value.to_bits() as *mut c_void
}

unsafe fn nat_rust_regexp_text(bytes: *const u8, length: usize, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::string_object::string_from_bytes(bytes, length, encoding, native_exception), payload) }
}

// Keep these tags in sync with OptionError above.
unsafe fn nat_rust_regexp_option_error(env: *mut c_void, option: Value, error: OptionError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome: RubyResult<u64> = match error {
        OptionError::Unknown => raise_message(env, c"ArgumentError", &[Part::Text(b"unknown regexp option: "), Part::Display(option)], native_exception),
        OptionError::NullByte => raise_message(env, c"ArgumentError", &[Part::Text(b"string contains null byte")], native_exception),
        OptionError::IntegerRange => {
            let negative = crate::send_with_arguments(env, option, c"negative?", &[], native_exception).map(|value| value.is_truthy());
            match negative {
                Ok(negative) => raise_message(
                    env, c"RangeError",
                    &[Part::Text(b"integer "), Part::Display(option), Part::Text(if negative { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" })],
                    native_exception,
                ),
                Err(error) => Err(error),
            }
        }
    };
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_regexp_option_warning(env: *mut c_void, option: Value, ignored: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let outcome = (|| {
        if ignored {
            crate::errors::warn(env, &[Part::Text(b"flags ignored")], native_exception)?;
        } else {
            crate::errors::verbose_warn(env, &[Part::Text(b"expected true or false as ignorecase: "), Part::Inspect(option)], native_exception)?;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_regexp_assert_mutable(env: *mut c_void, regexp: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(crate::assert_not_frozen(env, regexp, native_exception).map(|_| 0), payload) }
}

unsafe fn nat_rust_regexp_union_array(env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { crate::array_object::nat_rust_array_try_convert(env, argument, native_exception, payload) }
}

// Appends `part` to a Regexp.union source, after a "|" in the separator's
// encoding when there is one.
unsafe fn nat_rust_regexp_union_append(output: Value, part: Value, separator: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::encoding::{nat_rust_encoding_codepoint, nat_rust_encoding_property, CodepointOperation, EncodingProperty};
    let outcome = (|| {
        let output = string_pointer(output);
        if !separator.is_null() {
            let number = unsafe { crate::string_object::encoding_number(separator) };
            let mut bar = [b'|', 0, 0, 0];
            let mut length = 1;
            if !crate::encoding::is_ascii_compatible(number) && nat_rust_encoding_property(number, EncodingProperty::Dummy) == 0 {
                let codepoint = nat_rust_encoding_codepoint(number, CodepointOperation::FromUnicode, i64::from(b'|'));
                length = unsafe { crate::encoding::nat_rust_encoding_encode(number, codepoint, bar.as_mut_ptr()) };
            }
            crate::string_object::append_bytes(output, bar.as_ptr(), length, native_exception)?;
        }
        let part = string_pointer(part);
        unsafe {
            crate::string_object::append_bytes(
                output, crate::string_object::string_bytes_address(part), crate::string_object::string_length_at(part), native_exception,
            )?
        };
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_regexp_union_compile(env: *mut c_void, source: Value, encoding: *mut c_void, options: c_int, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let string = string_pointer(source);
    crate::string_object::set_encoding(string, encoding);
    unsafe { crate::object::nat_rust_freeze_value(source) };
    unsafe { nat_rust_new_regexp(env, string, options, null_mut(), native_exception, payload) }
}

// Keep these tags in sync with PatternError above.
unsafe fn nat_rust_regexp_pattern_error(env: *mut c_void, pattern: *mut c_void, error: PatternError, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::Part;
    let message: &[u8] = match error {
        PatternError::AlreadyInitialized => {
            return unsafe { write_outcome(raise_message::<u64>(env, c"TypeError", &[Part::Text(b"already initialized regexp")], native_exception), payload) };
        }
        PatternError::Uninitialized => {
            return unsafe { write_outcome(raise_message::<u64>(env, c"TypeError", &[Part::Text(b"uninitialized Regexp")], native_exception), payload) };
        }
        PatternError::OutOfMemory => {
            return unsafe {
                write_outcome(raise_message::<u64>(null_mut(), c"NoMemoryError", &[Part::Text(b"failed to allocate memory")], native_exception), payload)
            };
        }
        PatternError::UnicodeList => b"invalid Unicode list",
        PatternError::UnicodeRange => b"invalid Unicode range",
        PatternError::UnicodeEscape => b"invalid Unicode escape",
        PatternError::HexEscape => b"invalid hex escape",
        PatternError::ShortEscape => b"too short escape sequence",
        PatternError::BinarySource => b"/.../n has a non escaped non ASCII character in non ASCII-8BIT script",
        PatternError::BinaryUnicodeEscape => b"incompatible character encoding",
    };
    let outcome: RubyResult<u64> = raise_message(
        env, c"RegexpError",
        &[Part::Text(message), Part::Text(b": /"), Part::Display(Value::from_bits(pattern as u64)), Part::Text(b"/")],
        native_exception,
    );
    unsafe { write_outcome(outcome, payload) }
}

// The frozen pattern a Regexp keeps: the pattern itself when it's frozen
// and keeps its encoding, else a frozen copy.
unsafe fn nat_rust_regexp_snapshot(pattern: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let change_encoding = !encoding.is_null() && encoding != unsafe { crate::string_object::string_encoding(pattern) };
        if unsafe { nat_rust_value_is_frozen(Value::from_bits(pattern as u64)) } && !change_encoding {
            return Ok(pattern as u64);
        }
        let length = unsafe { crate::string_object::string_length_at(pattern) };
        let snapshot = crate::string_object::copy_string_span(pattern, 0, length, native_exception)?;
        if change_encoding {
            crate::string_object::set_encoding(string_pointer(snapshot), encoding);
        }
        unsafe { crate::object::nat_rust_freeze_value(snapshot) };
        Ok(snapshot.to_bits())
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_regexp_pattern_is_ascii(pattern: *mut c_void) -> bool {
    unsafe { crate::string_object::nat_rust_string_ascii_only(pattern) }
}

unsafe fn nat_rust_regexp_ascii_encoding(binary: bool) -> *mut c_void {
    if binary {
        unsafe { crate::string_object::nat_rust_binary_encoding() }
    } else {
        unsafe { crate::string_object::nat_rust_ascii_encoding() }
    }
}

unsafe fn nat_rust_onig_compile_regexp(
    env: *mut c_void, pattern: *mut c_void, start: *const u8, end: *const u8, options: c_int, encoding: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::errors::{Part, Part::Bytes};
    let onig = if encoding.is_null() { crate::onigmo::ascii() } else { unsafe { crate::onigmo::nat_rust_onig_encoding(encoding) } };
    let mut compiled = null_mut();
    let mut error = OnigErrorInfo { encoding: core::ptr::null(), par: null_mut(), par_end: null_mut() };
    let result = unsafe { onig_new(&mut compiled, start, end, options as c_uint, onig.cast(), OnigDefaultSyntax, &mut error) };
    if result == 0 {
        unsafe { payload.write(compiled as u64) };
        return Status::Ok;
    }
    let mut message = [0u8; ONIG_MAX_ERROR_MESSAGE_LEN];
    let length = unsafe { onig_error_code_to_str(message.as_mut_ptr(), result as isize, &mut error as *mut OnigErrorInfo) };
    let outcome: RubyResult<u64> = raise_message(
        env, c"RegexpError",
        &[Bytes(message.as_ptr(), (length.max(0) as usize).min(message.len())), Part::Text(b": /"), Part::Display(Value::from_bits(pattern as u64)), Part::Text(b"/")],
        native_exception,
    );
    unsafe { write_outcome(outcome, payload) }
}

pub(crate) unsafe fn nat_rust_regexp_ascii_compatible(encoding: *mut c_void) -> bool {
    crate::encoding::is_ascii_compatible(unsafe { crate::string_object::encoding_number(encoding) })
}

// Dummy encodings expose raw bytes without a character conversion.
pub(crate) unsafe fn nat_rust_regexp_quote_uses_ascii_bytes(encoding: *mut c_void) -> bool {
    let number = unsafe { crate::string_object::encoding_number(encoding) };
    crate::encoding::is_ascii_compatible(number)
        || crate::encoding::nat_rust_encoding_property(number, crate::encoding::EncodingProperty::Dummy) != 0
}

// The ASCII character at `offset`, moving past it; -1 for anything else.
pub(crate) unsafe fn nat_rust_regexp_quote_character(string: *mut c_void, offset: *mut usize) -> c_int {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    let encoding = unsafe { crate::string_object::string_encoding(string) };
    let number = unsafe { crate::string_object::encoding_number(encoding) };
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let start = unsafe { offset.read() };
    let mut size = 0;
    let valid = unsafe { crate::encoding::nat_rust_encoding_next_char(number, bytes, crate::string_object::string_length_at(string), offset, &mut size) };
    if size == 0 {
        unsafe { offset.write(start.wrapping_add(1)) };
        return -1;
    }
    if !valid {
        return -1;
    }
    let codepoint = unsafe { crate::encoding::nat_rust_encoding_decode(number, bytes.wrapping_add(start), size) };
    let ascii = if unsafe { nat_rust_regexp_quote_uses_ascii_bytes(encoding) } {
        codepoint
    } else {
        nat_rust_encoding_codepoint(number, CodepointOperation::ToUnicode, codepoint)
    };
    if (0..128).contains(&ascii) { ascii as c_int } else { -1 }
}

// Re-encodes ASCII bytes into `encoding`.
unsafe fn nat_rust_regexp_encode_ascii(
    bytes: *const u8, length: usize, encoding: *mut c_void, output: *mut u8, capacity: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    let number = unsafe { crate::string_object::encoding_number(encoding) };
    let mut offset: usize = 0;
    let mut index = 0;
    while index < length {
        let byte = unsafe { bytes.add(index).read() };
        let codepoint = nat_rust_encoding_codepoint(number, CodepointOperation::FromUnicode, i64::from(byte));
        let mut encoded = [0u8; 8];
        let size = unsafe { crate::encoding::nat_rust_encoding_encode(number, codepoint, encoded.as_mut_ptr()) };
        if size > capacity.wrapping_sub(offset) {
            let outcome: RubyResult<u64> = raise_message(null_mut(), c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")], native_exception);
            return unsafe { write_outcome(outcome, payload) };
        }
        unsafe { memcpy(output.add(offset).cast(), encoded.as_ptr().cast(), size) };
        offset = offset.wrapping_add(size);
        index = index.wrapping_add(1);
    }
    unsafe { payload.write(offset as u64) };
    Status::Ok
}

// Whether a group compiles on its own with these options.
unsafe fn nat_rust_regexp_valid_group(regexp: *mut c_void, start: *const u8, end: *const u8, options: c_int) -> bool {
    let mut inner = null_mut();
    let mut error = OnigErrorInfo { encoding: core::ptr::null(), par: null_mut(), par_end: null_mut() };
    let status = unsafe { onig_new(&mut inner, start, end, options as c_uint, onig_get_encoding(regexp), OnigDefaultSyntax, &mut error) };
    if status != 0 {
        return false;
    }
    unsafe { onig_free(inner) };
    true
}

// Regexp#=== input: a Symbol's name, else String.try_convert.
unsafe fn nat_rust_regexp_case_input(env: *mut c_void, subject: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if unsafe { crate::object::nat_rust_value_type(subject) } == crate::object::SYMBOL {
        crate::symbol_object::symbol_to_s(subject, native_exception)
    } else {
        crate::string_object::try_convert_string(env, subject, native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

// $_ when it's a String, else nil.
unsafe fn nat_rust_regexp_last_line(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::read_global(env, c"$_", native_exception)
        .map(|value| if unsafe { crate::object::is_string(value) } { value } else { Value::NIL });
    unsafe { write_value_outcome(outcome, payload) }
}

// Regexp#match input: a Symbol's name, else to_str.
unsafe fn nat_rust_regexp_match_input(env: *mut c_void, subject: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if unsafe { crate::object::nat_rust_value_type(subject) } == crate::object::SYMBOL {
        crate::symbol_object::symbol_to_s(subject, native_exception)
    } else {
        coerce_value(env, subject, ValueConversion::String, native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

// A MatchData over a frozen subject: the String itself when frozen, else a
// frozen copy of its class.
unsafe fn nat_rust_regexp_match_result(owner: *mut c_void, string: *mut c_void, region: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let mut subject = string;
        if !unsafe { nat_rust_value_is_frozen(Value::from_bits(string as u64)) } {
            let klass = crate::object::real_class(Value::from_bits(string as u64));
            let encoding = unsafe { crate::string_object::string_encoding(string) };
            let copy = crate::string_object::allocate_string(klass, encoding, native_exception)?;
            let pointer = string_pointer(copy);
            unsafe {
                crate::string_object::set_bytes(
                    pointer, crate::string_object::string_bytes_address(string), crate::string_object::string_length_at(string), native_exception,
                )?;
                crate::object::nat_rust_freeze_value(copy);
            }
            subject = pointer;
        }
        let mut detail = 0;
        let status = unsafe { crate::match_data_object::nat_rust_new_match_data(region, subject, owner, native_exception, &mut detail) };
        read_value_outcome(status, detail)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_regexp_search_error(env: *mut c_void, error: isize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut message = [0u8; ONIG_MAX_ERROR_MESSAGE_LEN];
    let length = unsafe { onig_error_code_to_str(message.as_mut_ptr(), error) };
    let outcome: RubyResult<u64> = raise_message(
        env, c"RuntimeError", &[crate::errors::Part::Bytes(message.as_ptr(), (length.max(0) as usize).min(message.len()))], native_exception,
    );
    unsafe { write_outcome(outcome, payload) }
}

// Keep these tags in sync with regexp_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum MatchOperation {
    Match,
    Predicate,
    CaseEqual,
    Index,
    LastLine,
}

fn check_initialized(env: *mut c_void, regexp: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let state = unsafe { regexp_state_address(regexp.to_bits() as *const c_void) };
    if unsafe { (*state).compiled.is_null() } {
        return pattern_error(env, null_mut(), PatternError::Uninitialized, native_exception);
    }
    Ok(())
}

pub(crate) fn match_at_byte_offset(
    env: *mut c_void, caller: *mut c_void, pattern: Value, string: *mut c_void,
    offset: usize, reverse: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    match_and_publish(env, caller, pattern, string, offset, SearchDirection::from_reverse(reverse), native_exception)
}

pub(crate) fn match_at_start(
    env: *mut c_void, caller: *mut c_void, pattern: Value, string: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<bool> {
    let result = match_and_publish(env, caller, pattern, string, 0, SearchDirection::Anchored, native_exception)?;
    Ok(!result.is_nil())
}

fn match_and_publish(
    env: *mut c_void, caller: *mut c_void, pattern: Value, string: *mut c_void,
    offset: usize, direction: SearchDirection, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut failed_search = false;
    let result = search_match(env, pattern, string, offset, direction, true, &mut failed_search, native_exception);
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
    supplied: bool, operation: MatchOperation, block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let position = supplied.then_some(position);
    let outcome = regexp_match(env, caller, pattern, subject, position, operation, block, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn regexp_match(
    env: *mut c_void, caller: *mut c_void, pattern: Value, subject: Value, position: Option<Value>,
    operation: MatchOperation, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let check_first = matches!(operation, MatchOperation::Match | MatchOperation::Predicate);
    if check_first {
        check_initialized(env, pattern, native_exception)?;
    }
    let index = match position {
        Some(position) => coerce_string_index(env, position, native_exception)?,
        None => 0,
    };
    let converted = match operation {
        MatchOperation::CaseEqual => {
            let status = unsafe { nat_rust_regexp_case_input(env, subject, native_exception, &mut detail) };
            read_value_outcome(status, detail)?
        }
        MatchOperation::LastLine => {
            let status = unsafe { nat_rust_regexp_last_line(env, native_exception, &mut detail) };
            read_value_outcome(status, detail)?
        }
        _ if subject.is_nil() => Value::NIL,
        _ => {
            let status = unsafe { nat_rust_regexp_match_input(env, subject, native_exception, &mut detail) };
            read_value_outcome(status, detail)?
        }
    };
    if !check_first && !converted.is_nil() {
        check_initialized(env, pattern, native_exception)?;
    }
    let string = if converted.is_nil() { null_mut() } else { converted.to_bits() as *mut c_void };
    let predicate = matches!(operation, MatchOperation::Predicate);
    let offset = if string.is_null() { None } else { regexp_start_byte(string, index, !predicate) };
    let Some(offset) = offset else {
        if predicate {
            return Ok(Value::from_bool(false));
        }
        unsafe { nat_rust_env_set_last_match(caller, Value::NIL) };
        return Ok(if matches!(operation, MatchOperation::CaseEqual) { Value::from_bool(false) } else { Value::NIL });
    };
    let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    if predicate {
        return search_match(env, pattern, string, offset, SearchDirection::Forward, false, &mut false, native_exception);
    }

    let result = match_at_byte_offset(env, caller, pattern, string, offset, false, native_exception)?;
    match operation {
        MatchOperation::CaseEqual => Ok(Value::from_bool(!result.is_nil())),
        MatchOperation::Index | MatchOperation::LastLine if !result.is_nil() => {
            Ok(first_capture_begin(result.to_bits() as *const c_void))
        }
        _ if !result.is_nil() && !block.is_null() => {
            unsafe { Block::new(env, block, native_exception) }.run(&[result])
        }
        _ => Ok(result),
    }
}

extern "C" {
}

fn regexp_state(regexp: Value) -> *mut RegexpState {
    unsafe { regexp_state_address(regexp.to_bits() as *const c_void) }.cast_mut()
}

fn regexp_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn match_with(
    env: *mut c_void, regexp: Value, args: &crate::rust_method::MethodArgs, operation: MatchOperation, block: *mut c_void, ne: *mut c_void,
) -> RubyResult<Value> {
    let subject = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let supplied = args.len() > 1;
    let position = if supplied { args.get(1) } else { Value::NIL };
    // The caller's frame receives $~.
    let caller = unsafe { crate::env::caller_environment(env) };
    regexp_outcome(|payload| unsafe {
        nat_rust_regexp_match(env, caller, regexp, subject, position, supplied, operation, block, ne, payload)
    })
}

fn render(env: *mut c_void, regexp: Value, inspect: bool, ne: *mut c_void) -> RubyResult<Value> {
    let state = regexp_state(regexp);
    let encoding = unsafe { nat_rust_regexp_encoding(state) };
    regexp_outcome(|payload| unsafe { nat_rust_render_regexp(env, state, encoding, inspect, ne, payload) })
}

fn is_initialized(regexp: Value) -> bool {
    !unsafe { (*regexp_state(regexp)).compiled }.is_null()
}

crate::rust_method::rust_method!(nat_rust_regexp_compile, |env, class, args, _, _, ne| {
    let regexp = crate::send_with_arguments(env, class, c"allocate", &[], ne)?;
    if args.len() > 1 {
        crate::send_with_arguments(env, regexp, c"initialize", &[args.get(0), args.get(1)], ne)?;
    } else {
        crate::send_with_arguments(env, regexp, c"initialize", &[args.get(0)], ne)?;
    }
    Ok(regexp)
});
crate::rust_method::rust_method!(nat_rust_regexp_escape, |env, _, args, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_quote(env, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_last_match_method, |env, _, args, _, _, ne| {
    let supplied = args.len() > 0;
    let key = if supplied { args.get(0) } else { Value::NIL };
    let caller = unsafe { crate::env::caller_environment(env) };
    regexp_outcome(|payload| unsafe { nat_rust_regexp_last_match(env, caller, key, supplied, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_try_convert_method, |env, _, args, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_try_convert(env, args.get(0), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_union_method, |env, _, args, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_union(env, args.frame(), args.len(), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_case_equal, |env, regexp, args, _, _, ne| {
    match_with(env, regexp, &args, MatchOperation::CaseEqual, core::ptr::null_mut(), ne).map(|value| Value::from_bool(value.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_regexp_match_operator, |env, regexp, args, _, _, ne| {
    match_with(env, regexp, &args, MatchOperation::Index, core::ptr::null_mut(), ne)
});
crate::rust_method::rust_method!(nat_rust_regexp_tilde, |env, regexp, args, _, _, ne| {
    match_with(env, regexp, &args, MatchOperation::LastLine, core::ptr::null_mut(), ne)
});
crate::rust_method::rust_method!(nat_rust_regexp_match_method, |env, regexp, args, _, block, ne| {
    match_with(env, regexp, &args, MatchOperation::Match, block, ne)
});
crate::rust_method::rust_method!(nat_rust_regexp_match_p, |env, regexp, args, _, _, ne| {
    match_with(env, regexp, &args, MatchOperation::Predicate, core::ptr::null_mut(), ne).map(|value| Value::from_bool(value.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_regexp_casefold_p, |env, regexp, _, _, _, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_read_options(env, regexp_state(regexp), true, ne, &mut detail) };
    Ok(Value::from_bool(crate::read_outcome(status, detail)? != 0))
});
crate::rust_method::rust_method!(nat_rust_regexp_options_method, |env, regexp, _, _, _, ne| {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_read_options(env, regexp_state(regexp), false, ne, &mut detail) };
    Ok(Value::from_fixnum(crate::read_outcome(status, detail)? as i32 as i64))
});
crate::rust_method::rust_method!(nat_rust_regexp_encoding_method, |_, regexp, _, _, _, _| {
    Ok(Value::from_bits(unsafe { nat_rust_regexp_encoding(regexp_state(regexp)) } as u64))
});
crate::rust_method::rust_method!(nat_rust_regexp_eql, |env, regexp, args, _, _, ne| {
    extern "C" {
    }
    let other = args.get(0);
    if !unsafe { crate::object::is_regexp(other) } {
        return Ok(Value::from_bool(false));
    }
    let mut detail = 0;
    let status = unsafe {
        nat_rust_regexp_equal_checked(
            env, regexp.to_bits() as *const c_void, regexp_state(regexp), other.to_bits() as *const c_void, regexp_state(other), ne, &mut detail,
        )
    };
    Ok(Value::from_bool(crate::read_outcome(status, detail)? != 0))
});
crate::rust_method::rust_method!(nat_rust_regexp_fixed_encoding_p, |_, regexp, _, _, _, _| {
    Ok(Value::from_bool(unsafe { nat_rust_regexp_fixed_encoding(regexp_state(regexp)) }))
});
crate::rust_method::rust_method!(nat_rust_regexp_hash_method, |env, regexp, _, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_hash(env, regexp_state(regexp), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_initialize_method, |env, regexp, args, _, _, ne| {
    let option = if args.len() > 1 { args.get(1) } else { Value::NIL };
    regexp_outcome(|payload| unsafe { nat_rust_regexp_initialize(regexp_state(regexp), env, regexp, args.get(0), option, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_inspect, |env, regexp, _, _, _, ne| {
    if !is_initialized(regexp) {
        return crate::kernel_module::default_inspect(env, regexp, ne);
    }
    render(env, regexp, true, ne)
});
crate::rust_method::rust_method!(nat_rust_regexp_named_captures, |env, regexp, _, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_captures(env, regexp.to_bits() as *const c_void, regexp_state(regexp), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_names, |env, regexp, _, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_captures(env, regexp.to_bits() as *const c_void, regexp_state(regexp), false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_source_method, |env, regexp, _, _, _, ne| {
    regexp_outcome(|payload| unsafe { nat_rust_regexp_source(env, regexp.to_bits() as *const c_void, regexp_state(regexp), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_regexp_to_s, |env, regexp, _, _, _, ne| {
    if !is_initialized(regexp) {
        return crate::integer_methods::integer_error(env, c"TypeError", c"uninitialized Regexp", ne);
    }
    render(env, regexp, false, ne)
});

unsafe fn regexp_conversion_error(env: *mut c_void, argument: Value, converted: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let parts = [
            Part::Text(b"can't convert "), Part::ClassOf(argument), Part::Text(b" to Regexp ("), Part::ClassOf(argument),
            Part::Text(b"#to_regexp gives "), Part::ClassOf(converted), Part::Text(b")"),
        ];
        raise(env, c"TypeError", &parts, native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn regexp_union_encoding_error(env: *mut c_void, left: *mut c_void, right: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let left = Value::from_bits(left as u64);
        if right.is_null() {
            raise(env, c"ArgumentError", &[Part::Text(b"ASCII incompatible encoding: "), Part::Display(left)], native_exception)
        } else {
            let parts = [Part::Text(b"incompatible encodings: "), Part::Display(left), Part::Text(b" and "), Part::Display(Value::from_bits(right as u64))];
            raise(env, c"ArgumentError", &parts, native_exception)
        }
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn regexp_conversion(env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = match crate::responds_to(env, argument, c"to_regexp", native_exception) {
        Ok(true) => crate::send_with_arguments(env, argument, c"to_regexp", &[], native_exception),
        Ok(false) => Ok(Value::NIL),
        Err(error) => Err(error),
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// A Regexp is an object header followed by its RegexpState. Rust lays the
// object out itself; there's no C++ class.
const REGEXP_STATE_OFFSET: usize = 48;
const REGEXP_SIZE: usize = REGEXP_STATE_OFFSET + core::mem::size_of::<RegexpState>();

unsafe fn regexp_state_address(owner: *const c_void) -> *const RegexpState {
    (owner as *const u8).wrapping_add(REGEXP_STATE_OFFSET) as *const RegexpState
}

/// The state of a Regexp, for the native callers that pass it to the
/// `nat_rust_regexp_*` functions.
#[no_mangle]
extern "C" fn nat_rust_regexp_state(regexp: Value) -> *mut RegexpState {
    regexp_state(regexp)
}

fn allocate_regexp(klass: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let cell = crate::object::allocate_object(klass, crate::object::REGEXP, REGEXP_SIZE, native_exception)?;
    let regexp = Value::from_bits(cell as u64);
    unsafe { nat_rust_init_regexp(regexp_state(regexp)) };
    Ok(regexp)
}

fn regexp_class() -> *mut c_void {
    unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::Regexp) }
}

/// Regexp.allocate, or the Regexp class when `klass` is null.
///
/// # Safety
///
/// `klass` must be null or a live class, and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_regexp(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let klass = if klass.to_bits() == 0 { regexp_class() } else { klass.to_bits() as *mut c_void };
    unsafe { write_value_outcome(allocate_regexp(klass, native_exception), payload) }
}

/// A Regexp compiled from `pattern`, a String.
///
/// # Safety
///
/// The environment, pattern, and encoding (when not null) must be live, and
/// the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_new_regexp(
    env: *mut c_void, pattern: *mut c_void, options: c_int, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let regexp = allocate_regexp(regexp_class(), native_exception)?;
        let status = unsafe { nat_rust_compile_regexp(regexp_state(regexp), env, pattern, options, encoding, native_exception, payload) };
        read_outcome(status, unsafe { *payload })?;
        Ok(regexp)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// A Regexp compiled from `pattern` without calling Regexp.new.
pub(crate) fn new_regexp(env: *mut c_void, pattern: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_new_regexp(env, pattern, 0, core::ptr::null_mut(), native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// Regexp.allocate followed by initialize(pattern).
pub(crate) fn compile_regexp(env: *mut c_void, pattern: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let regexp = allocate_regexp(regexp_class(), native_exception)?;
    crate::send_with_arguments(env, regexp, c"initialize", &[pattern], native_exception)?;
    Ok(regexp)
}

/// Raises TypeError for an uninitialized Regexp, else returns its source.
pub(crate) fn initialized_pattern(env: *mut c_void, regexp: Value, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    if !is_initialized(regexp) {
        return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"uninitialized Regexp")], native_exception);
    }
    Ok(unsafe { (*regexp_state(regexp)).pattern }.cast_mut())
}

pub(crate) fn regexp_engine(regexp: *mut c_void) -> *mut c_void {
    unsafe { (*regexp_state(Value::from_bits(regexp as u64))).compiled }
}

pub(crate) fn regexps_equal(left: *mut c_void, right: *mut c_void) -> bool {
    let (left_state, right_state) = (regexp_state(Value::from_bits(left as u64)), regexp_state(Value::from_bits(right as u64)));
    unsafe { nat_rust_regexp_equal(left, left_state, right, right_state) }
}

pub(crate) fn regexp_digest(env: *mut c_void, regexp: *mut c_void, native_exception: *mut c_void) -> RubyResult<i64> {
    let mut detail = 0;
    let status = unsafe { nat_rust_regexp_hash(env, regexp_state(Value::from_bits(regexp as u64)), native_exception, &mut detail) };
    Ok(read_value_outcome(status, detail)?.as_fixnum().unwrap_or(0))
}

pub(crate) fn regexp_names(env: *mut c_void, regexp: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let state = regexp_state(Value::from_bits(regexp as u64));
    let status = unsafe { nat_rust_regexp_captures(env, regexp, state, false, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// A copy of a Regexp, for dup and clone. Like Regexp.new(source), it's a
/// plain Regexp that doesn't share the source's state.
///
/// # Safety
///
/// `source` must be a live Regexp and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_regexp_object(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let regexp = allocate_regexp(regexp_class(), native_exception)?;
        let status = unsafe { nat_rust_copy_regexp(regexp_state(regexp), env, source.to_bits() as *const c_void, native_exception, payload) };
        read_outcome(status, unsafe { *payload })?;
        Ok(regexp)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    unsafe { nat_rust_drop_regexp(regexp_state(Value::from_bits(object as u64))) };
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_trace_regexp(regexp_state(Value::from_bits(object as u64)), visitor, native_exception, payload) }
}

pub(crate) fn regexp_value_encoding(regexp: Value) -> *mut c_void {
    regexp_encoding(unsafe { &*regexp_state(regexp) })
}

// The encoding flags the compiler emits for Regexp literals.
const EUC_JP_LITERAL: c_int = 1;
const BINARY_LITERAL: c_int = 2;

/// A frozen Regexp literal. EUC-JP literals (`/.../e`) compile in EUC-JP;
/// binary ones (`/.../n`) keep their source bytes as ASCII-8BIT.
pub(crate) fn literal_regexp(
    env: *mut c_void, bytes: *const core::ffi::c_char, size: u64, options: c_int, encoding_flag: c_int, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let source_encoding = if encoding_flag == BINARY_LITERAL { unsafe { crate::string_object::nat_rust_binary_encoding() } } else { crate::string_object::utf8_encoding() };
    let pattern = crate::string_object::string_from_bytes(bytes.cast(), size as usize, source_encoding, native_exception)?;
    let encoding = if encoding_flag == EUC_JP_LITERAL { unsafe { crate::encoding::nat_rust_encoding_named(c"EUC-JP".as_ptr()) } } else { core::ptr::null_mut() };
    frozen_regexp(env, pattern, options, encoding, native_exception)
}

/// A frozen Regexp from an interpolated pattern. The flag (1 for EUC-JP, 2
/// for UTF-8) only chooses the encoding when the pattern is ASCII-only.
pub(crate) fn interpolated_regexp(env: *mut c_void, pattern: Value, options: c_int, encoding_flag: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    const UTF8_INTERPOLATION: c_int = 2;
    let mut encoding = core::ptr::null_mut();
    if unsafe { crate::string_object::nat_rust_string_ascii_only(pattern.to_bits() as *mut c_void) } {
        if encoding_flag == EUC_JP_LITERAL {
            encoding = unsafe { crate::encoding::nat_rust_encoding_named(c"EUC-JP".as_ptr()) };
        } else if encoding_flag == UTF8_INTERPOLATION {
            encoding = crate::string_object::utf8_encoding();
        }
    }
    frozen_regexp(env, pattern, options, encoding, native_exception)
}

fn frozen_regexp(env: *mut c_void, pattern: Value, options: c_int, encoding: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut payload = 0;
    let status = unsafe { nat_rust_new_regexp(env, pattern.to_bits() as *mut c_void, options, encoding, native_exception, &mut payload) };
    let regexp = read_value_outcome(status, payload)?;
    unsafe { crate::object::nat_rust_freeze_value(regexp) };
    Ok(regexp)
}
