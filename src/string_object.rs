use crate::array_object::nat_rust_collect_array_element;
use crate::{
    args::nat_rust_argument_value, box_complex,
    encoding::{previous_string_codepoint, quote_character, string_char_boundary, string_next_character, string_single_byte_encoding},
    float_object::{box_float, float_operand}, rational_object::{rational_parts, scale_rational}, array_object::ArrayHandle, array_storage::{range_width, resolve_index},
    env::{caller_environment, nat_rust_env_set_last_match},
    hash_object::nat_rust_hash_ref,
    match_data_object::{capture, last_capture, lookup_capture, lookup_capture_span, nat_rust_match_named_count, nat_rust_match_subject, surrounding_capture, CaptureSpan},
    regexp_object::{is_empty_pattern, match_at_byte_offset, match_at_start, nat_rust_regexp_ascii_compatible, nat_rust_regexp_quote, nat_rust_regexp_quote_character,
        nat_rust_regexp_quote_uses_ascii_bytes, regexp_match, MatchOperation, SearchRegion},
    value::{coerce_value, conversion_error, ConversionError, ValueConversion},
    compare_elements, instance_variables::allocate, nat_rust_visit_cell, object::{duplicate_value, nat_rust_freeze_value, nat_rust_value_is_frozen},
    read_outcome, with_comparison, Comparison, RecursionFrame,
    read_value_outcome, responds_to, send_without_arguments, write_outcome, write_value_outcome, Block, RubyResult, Status, Value,
};
use core::cmp::Ordering;
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{addr_of_mut, null_mut};

struct LiteralRoots {
    slots: *const *mut c_void,
    count: usize,
    next: *mut LiteralRoots,
}

// Compiled literal slots have process lifetime. The native GC lock
// serializes cache updates, registration, and tracing.
static mut ROOTS: *mut LiteralRoots = null_mut();

// A String literal: chilled for status 1 (it warns before its first
// mutation), frozen for status 2.
fn create_literal_string(bytes: *const c_char, size: u64, encoding: *const c_char, status: c_int, native_exception: *mut c_void) -> RubyResult<Value> {
    let encoding = unsafe { crate::encoding::nat_rust_encoding_named(encoding) };
    let string = string_from_bytes(bytes.cast(), size as usize, encoding, native_exception)?;
    match status {
        1 => unsafe { (*string_data(string.to_bits() as *mut c_void)).chilled = 1 },
        2 => unsafe { crate::object::nat_rust_freeze_value(string) },
        _ => {}
    }
    Ok(string)
}

/// # Safety
///
/// The caller holds the GC lock and the initialized pointer slots stay live
/// for the process. Empty slots are allowed while a native unit initializes.
#[no_mangle]
unsafe extern "C" fn nat_rust_register_literal_strings(slots: *const *mut c_void, count: usize) {
    if count == 0 {
        return;
    }
    let roots = addr_of_mut!(ROOTS);
    let entry = allocate(LiteralRoots { slots, count, next: unsafe { *roots } });
    unsafe { *roots = entry };
}

/// # Safety
///
/// The caller holds the GC lock and supplies a live string descriptor and
/// writable outcomes. A non-null cache is a process-lifetime string slot.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_load_string_literal(
    _env: *mut c_void, bytes: *const c_char, size: u64, encoding: *const c_char, status: c_int,
    cache: *mut *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !cache.is_null() {
            let current = unsafe { *cache };
            if !current.is_null() {
                return Ok(Value::from_bits(current as u64));
            }
        }
        let value = create_literal_string(bytes, size, encoding, status, native_exception)?;
        if !cache.is_null() {
            unsafe {
                nat_rust_register_literal_strings(cache, 1);
                *cache = value.to_bits() as *mut c_void;
            }
        }
        Ok(value)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_literal_strings(
    visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut current = unsafe { *addr_of_mut!(ROOTS) };
        while let Some(entry) = unsafe { current.as_ref() } {
            let mut index = 0;
            while index < entry.count {
                let string = unsafe { *entry.slots.add(index) };
                if !string.is_null() {
                    let mut detail = 0;
                    let status = unsafe { nat_rust_visit_cell(visitor, string, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
                index = index.wrapping_add(1);
            }
            current = entry.next;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

// Keep this in sync with StringIteration in string_object.hpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum StringIteration {
    Byte,
    Character,
    EachCodepoint,
    Codepoint,
    Grapheme,
}

extern "C" {
}

fn next_element(
    env: *mut c_void, string: *mut c_void, mode: StringIteration, offset: &mut usize,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    if matches!(mode, StringIteration::Byte) {
        let byte = unsafe { nat_rust_string_byte_at(string, *offset) };
        if byte < 0 {
            return Ok(Value::NIL);
        }
        *offset = offset.wrapping_add(1);
        return Ok(Value::from_fixnum(i64::from(byte)));
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_next_string_element(env, string, mode, offset, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

enum IterationDestination {
    Block(Block),
    Array(Value),
}

/// # Safety
///
/// The native caller supplies a live receiver, environment, optional block,
/// and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_iterate_string(
    env: *mut c_void, string: *mut c_void, block: *mut c_void, mode: StringIteration, collect: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let mut destination = if !block.is_null() {
            IterationDestination::Block(unsafe { Block::new(env, block, native_exception) })
        } else if collect {
            if matches!(mode, StringIteration::Codepoint) {
                let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
            let capacity = if matches!(mode, StringIteration::Byte) {
                unsafe { crate::string_object::string_length_at(string) }
            } else {
                0
            };
            let (_, array) = ArrayHandle::create(capacity, native_exception)?;
            IterationDestination::Array(array)
        } else {
            let (method, size): (&core::ffi::CStr, crate::block::NativeBlockBody) = match mode {
                StringIteration::Byte => (c"each_byte", string_bytesize_block),
                StringIteration::Character => (c"each_char", string_size_block),
                StringIteration::EachCodepoint => (c"each_codepoint", string_size_block),
                StringIteration::Grapheme => (c"each_grapheme_cluster", string_size_block),
                StringIteration::Codepoint => unsafe { abort() },
            };
            return crate::block::sized_enumerator(env, Value::from_bits(string as u64), method, &[], Some(size), Value::NIL, native_exception);
        };

        let mut offset = 0;
        loop {
            // Keep the offset across yields and re-read the live string on the next step.
            let value = next_element(env, string, mode, &mut offset, native_exception)?;
            if value.is_nil() {
                break;
            }
            match &mut destination {
                IterationDestination::Block(block) => { block.run(&[value])?; }
                IterationDestination::Array(array) => {
                    let status = unsafe { nat_rust_collect_array_element(*array, value, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
            }
        }

        Ok(match destination {
            IterationDestination::Block(_) => Value::from_bits(string as u64),
            IterationDestination::Array(array) => array,
        })
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

pub(crate) fn try_convert_string(env: *mut c_void, argument: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::is_string(argument) } {
        return Ok(argument);
    }
    if !responds_to(env, argument, c"to_str", native_exception)? {
        return Ok(Value::NIL);
    }
    let result = send_without_arguments(env, argument, c"to_str", native_exception)?;
    if result.is_nil() || unsafe { crate::object::is_string(result) } {
        return Ok(result);
    }
    conversion_error(env, argument, c"String", ConversionError::BadResult(c"to_str", result), native_exception)
}

/// # Safety
///
/// The caller keeps the argument and environment live through Ruby calls.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_try_convert(
    env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(try_convert_string(env, argument, native_exception), payload) }
}

pub(crate) fn string_match_pattern(env: *mut c_void, argument: Value, literal: bool, native_exception: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::is_regexp(argument) } {
        return Ok(argument);
    }
    let mut detail = 0;
    let source = try_convert_string(env, argument, native_exception)?;
    if source.is_nil() {
        use crate::errors::Part;
        let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(argument), Part::Text(b" (expected Regexp)")];
        return crate::errors::raise(env, c"TypeError", &parts, native_exception);
    }
    let source = if literal {
        let status = unsafe { nat_rust_regexp_quote(env, source, native_exception, &mut detail) };
        read_value_outcome(status, detail)?
    } else {
        source
    };
    crate::regexp_object::new_regexp(env, source.to_bits() as *mut c_void, native_exception)
}

pub(crate) fn string_match_index(
    env: *mut c_void, subject: Value, pattern: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if unsafe { crate::object::is_regexp(pattern) } {
        let caller = unsafe { caller_environment(env) };
        return regexp_match(env, caller, pattern, subject, None, MatchOperation::Index, null_mut(), native_exception);
    }
    if unsafe { crate::object::is_string(pattern) } {
        return crate::errors::raise(env, c"TypeError", &[crate::errors::Part::Text(b"type mismatch: String given")], native_exception);
    }
    let mut detail = 0;
    let status = unsafe { reverse_string_match(env, pattern, subject, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// # Safety
///
/// The caller keeps the environment and arguments live through dispatch.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_match_index(
    env: *mut c_void, subject: Value, pattern: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(string_match_index(env, subject, pattern, native_exception), payload) }
}

pub(crate) fn dispatch_regexp_match(
    env: *mut c_void, pattern: Value, subject: Value, position: Option<Value>, block: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let caller = unsafe { caller_environment(env) };
    let mut detail = 0;
    let status = unsafe {
        string_send_regexp_match(
            caller, pattern, subject, position.unwrap_or(Value::NIL), position.is_some(), native_exception, &mut detail,
        )
    };
    let result = read_value_outcome(status, detail)?;
    if result.is_nil() || block.is_null() {
        return Ok(result);
    }
    unsafe { Block::new(env, block, native_exception) }.run(&[result])
}

/// # Safety
///
/// The native caller supplies a live frame, receiver, pattern, optional block,
/// and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_string(
    env: *mut c_void, string: Value, argument: Value, position: Value, supplied: bool, block: *mut c_void,
    predicate: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let pattern = string_match_pattern(env, argument, false, native_exception)?;
        if predicate {
            return regexp_match(env, null_mut(), pattern, string, supplied.then_some(position),
                MatchOperation::Predicate, null_mut(), native_exception);
        }
        dispatch_regexp_match(env, pattern, string, supplied.then_some(position), block, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn replacement_character(
    source: *mut c_void, offset: &mut usize, length: usize, ascii_bytes: bool,
) -> Option<u8> {
    if *offset >= length {
        return None;
    }
    let first = unsafe { *crate::string_object::string_bytes_address(source).add(*offset) };
    if ascii_bytes && first.is_ascii() {
        *offset = offset.wrapping_add(1);
        return Some(first);
    }
    let character = unsafe { nat_rust_regexp_quote_character(source, offset) };
    u8::try_from(character).ok()
}

fn append_encoded_span(
    env: *mut c_void, output: *mut c_void, source: *mut c_void, start: usize, end: usize,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    if start == end {
        return Ok(());
    }
    let length = end.wrapping_sub(start);
    if unsafe { crate::string_object::string_encoding(output) == crate::string_object::string_encoding(source) } {
        append_string_span(env, output, source, start, length, native_exception)
    } else {
        let literal = copy_string_span(source, start, length, native_exception)?;
        append_string(env, output, literal.to_bits() as *mut c_void, native_exception)
    }
}

fn expand_replacement(
    env: *mut c_void, source: *mut c_void, matched: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let match_data = matched.to_bits() as *const c_void;
    let length = unsafe { crate::string_object::string_length_at(source) };
    let encoding = unsafe { crate::string_object::string_encoding(source) };
    let ascii_bytes = unsafe { nat_rust_regexp_quote_uses_ascii_bytes(encoding) };
    let mut output = Value::NIL;
    let mut literal_start = 0;
    let mut position = 0;
    while position < length {
        let start = position;
        if replacement_character(source, &mut position, length, ascii_bytes) != Some(b'\\') {
            continue;
        }
        let escape = position;
        let code = replacement_character(source, &mut position, length, ascii_bytes);
        let replacement = match code {
            Some(b'&' | b'0') => capture(match_data, 0, native_exception)?,
            Some(number @ b'1'..=b'9') => {
                if unsafe { nat_rust_match_named_count(match_data) } == 0 {
                    capture(match_data, number.wrapping_sub(b'0') as usize, native_exception)?
                } else {
                    Value::NIL
                }
            }
            Some(b'`') => surrounding_capture(match_data, false, native_exception)?,
            Some(b'\'') => surrounding_capture(match_data, true, native_exception)?,
            Some(b'+') => last_capture(match_data, native_exception)?,
            Some(b'\\') => Value::NIL,
            Some(b'k') => {
                let mut name_start = position;
                if replacement_character(source, &mut name_start, length, ascii_bytes) != Some(b'<') {
                    continue;
                }
                position = name_start;
                let name_end = loop {
                    if position == length {
                        let message = crate::errors::Part::Text(b"invalid group name reference format");
                        return crate::errors::raise(env, c"RuntimeError", &[message], native_exception);
                    }
                    let character_start = position;
                    if replacement_character(source, &mut position, length, ascii_bytes) == Some(b'>') {
                        break character_start;
                    }
                };
                let name = copy_string_span(source, name_start, name_end.wrapping_sub(name_start), native_exception)?;
                lookup_capture(env, matched, name, native_exception)?
            }
            _ => continue,
        };
        if output.is_nil() {
            output = allocate_sized_string(0, encoding, native_exception)?.0;
        }
        let destination = output.to_bits() as *mut c_void;
        let literal_end = if code == Some(b'\\') { escape } else { start };
        append_encoded_span(env, destination, source, literal_start, literal_end, native_exception)?;
        if !replacement.is_nil() {
            append_string(env, destination, replacement.to_bits() as *mut c_void, native_exception)?;
        }
        literal_start = position;
    }
    if output.is_nil() {
        Ok(Value::from_bits(source as u64))
    } else {
        append_encoded_span(env, output.to_bits() as *mut c_void, source, literal_start, length, native_exception)?;
        Ok(output)
    }
}

#[derive(PartialEq, Eq)]
struct StringShape {
    address: usize,
    length: usize,
}

fn string_shape(string: *mut c_void) -> StringShape {
    unsafe { StringShape { address: crate::string_object::string_bytes_address(string) as usize, length: crate::string_object::string_length_at(string) } }
}

fn string_modified<T>(env: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    crate::errors::raise(env, c"RuntimeError", &[crate::errors::Part::Text(b"string modified")], native_exception)
}

extern "C" {
}

enum SubstitutionReplacement {
    Template(*mut c_void),
    Hash(*mut c_void),
    Block(Block),
}

impl SubstitutionReplacement {
    fn expand(&mut self, env: *mut c_void, matched: Value, native_exception: *mut c_void) -> RubyResult<Value> {
        let mut detail = 0;
        let result = match self {
            Self::Template(source) => return expand_replacement(env, *source, matched, native_exception),
            Self::Hash(hash) => {
                let key = capture(matched.to_bits() as *const c_void, 0, native_exception)?;
                let status = unsafe { nat_rust_hash_ref(env, *hash, key, native_exception, &mut detail) };
                read_value_outcome(status, detail)?
            }
            Self::Block(block) => {
                let value = capture(matched.to_bits() as *const c_void, 0, native_exception)?;
                block.run(&[value])?
            }
        };
        coerce_value(env, result, ValueConversion::Stringify, native_exception)
    }
}

/// # Safety
///
/// The native caller keeps the frames, strings, arguments, and optional block
/// live across allocations and Ruby calls. Both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_substitute_string(
    env: *mut c_void, caller: *mut c_void, string: *mut c_void, argument: Value,
    replacement: Value, supplied: bool, block: *mut c_void, global: bool, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if inplace {
            let status = unsafe { nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        let mut replacement = if supplied {
            let status = unsafe { nat_rust_coerce_substitution_replacement(env, replacement, native_exception, &mut detail) };
            let replacement = read_value_outcome(status, detail)?;
            let object = replacement.to_bits() as *mut c_void;
            if unsafe { crate::object::is_string(replacement) } {
                SubstitutionReplacement::Template(object)
            } else {
                SubstitutionReplacement::Hash(object)
            }
        } else if !block.is_null() {
            SubstitutionReplacement::Block(unsafe { Block::new(env, block, native_exception) })
        } else {
            let status = unsafe {
                nat_rust_substitution_without_replacement(env, string, argument, global, inplace, native_exception, &mut detail)
            };
            return read_value_outcome(status, detail);
        };
        let pattern = string_match_pattern(env, argument, true, native_exception)?;
        let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let shape = string_shape(string);
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        let (result, _) = allocate_sized_string(0, encoding, native_exception)?;
        let output = result.to_bits() as *mut c_void;
        let mut source = string;
        let mut cursor = 0;
        let mut last = Value::NIL;
        loop {
            let matched = match_at_byte_offset(env, caller, pattern, string, cursor, false, native_exception)?;
            if matched.is_nil() {
                break;
            }
            last = matched;
            let (begin, end) = crate::match_data_object::match_byte_span(matched);
            if !global && !inplace {
                // Non-mutating sub works from the original string even if the callback edits it.
                source = unsafe { nat_rust_match_subject(matched.to_bits() as *const c_void) };
            }
            append_encoded_span(env, output, source, cursor, begin, native_exception)?;
            let part = replacement.expand(env, matched, native_exception)?;
            if (global || inplace) && string_shape(string) != shape {
                return string_modified(env, native_exception);
            }
            if inplace && unsafe { nat_rust_value_is_frozen(Value::from_bits(string as u64)) } {
                let status = unsafe { nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
            append_string(env, output, part.to_bits() as *mut c_void, native_exception)?;
            cursor = end;
            if !global {
                break;
            }
            if begin == end {
                if cursor == shape.length {
                    break;
                }
                unsafe { string_next_character(string, &mut cursor) };
                append_encoded_span(env, output, string, end, cursor, native_exception)?;
            }
        }
        if global {
            unsafe { nat_rust_env_set_last_match(caller, last) };
        }
        if inplace && last.is_nil() {
            return Ok(Value::NIL);
        }
        let length = unsafe { crate::string_object::string_length_at(source) };
        append_encoded_span(env, output, source, cursor, length, native_exception)?;
        if inplace {
            let status = unsafe { nat_rust_replace_string_contents(env, string, output, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The native caller supplies live frames, a string, an optional block, and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_scan_string(
    env: *mut c_void, caller: *mut c_void, string: *mut c_void, argument: Value, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let pattern = scan_pattern(env, argument, native_exception)?;
        let mut destination = if block.is_null() {
            let (_, array) = ArrayHandle::create(0, native_exception)?;
            IterationDestination::Array(array)
        } else {
            IterationDestination::Block(unsafe { Block::new(env, block, native_exception) })
        };
        let shape = string_shape(string);
        let mut last = Value::NIL;
        let mut offset = 0;
        loop {
            let matched = match_at_byte_offset(env, caller, pattern, string, offset, false, native_exception)?;
            if matched.is_nil() {
                break;
            }
            last = matched;
            unsafe { nat_rust_env_set_last_match(env, matched) };
            let (begin, end) = crate::match_data_object::match_byte_span(matched);
            offset = end;
            let empty = begin == end;
            let element = crate::match_data_object::scan_result(matched, native_exception)?;
            match &mut destination {
                IterationDestination::Block(block) => {
                    block.run(&[element])?;
                    if shape != string_shape(string) {
                        return string_modified(env, native_exception);
                    }
                }
                IterationDestination::Array(array) => {
                    let status = unsafe { nat_rust_collect_array_element(*array, element, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
            }
            // Search can find an empty match after the previous cursor.
            // Advance from the actual match end by an encoded character.
            if empty && !unsafe { string_next_character(string, &mut offset) } {
                break;
            }
        }
        unsafe { nat_rust_env_set_last_match(caller, last) };
        Ok(match destination {
            IterationDestination::Block(_) => Value::from_bits(string as u64),
            IterationDestination::Array(array) => array,
        })
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn memmem(haystack: *const c_void, haystack_len: usize, needle: *const c_void, needle_len: usize) -> *const u8;
}

fn find_bytes(bytes: *const u8, length: usize, needle: *const u8, width: usize, start: usize) -> Option<usize> {
    let found = unsafe { memmem(bytes.add(start).cast(), length.wrapping_sub(start), needle.cast(), width) };
    (!found.is_null()).then(|| (found as usize).wrapping_sub(bytes as usize))
}

extern "C" {
}

fn find_line_break(
    string: *mut c_void, length: usize, separator: *mut c_void, width: usize, mut start: usize,
) -> Option<usize> {
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let needle = unsafe { crate::string_object::string_bytes_address(separator) };
    while start < length {
        let found = find_bytes(bytes, length, needle, width, start)?;
        if unsafe { string_char_boundary(string, found) } {
            return Some(found);
        }
        start = found.wrapping_add(1);
    }
    None
}

struct LineBreak {
    string: *mut c_void,
    width: usize,
}

impl LineBreak {
    fn encoded(encoding: *mut c_void, cr: bool, native_exception: *mut c_void) -> RubyResult<Self> {
        let mut detail = 0;
        let status = unsafe { nat_rust_line_break_character(encoding, cr, native_exception, &mut detail) };
        let string = read_value_outcome(status, detail)?.to_bits() as *mut c_void;
        Ok(Self { string, width: unsafe { crate::string_object::string_length_at(string) } })
    }

    fn at(&self, string: *mut c_void, length: usize, start: usize) -> bool {
        start <= length && self.width <= length.wrapping_sub(start) && unsafe {
            memcmp(crate::string_object::string_bytes_address(string).add(start).cast(), crate::string_object::string_bytes_address(self.string).cast(), self.width) == 0
        }
    }
}

fn line_break_end(
    string: *mut c_void, length: usize, mut start: usize, lf: &LineBreak, cr: &LineBreak,
) -> Option<usize> {
    if cr.at(string, length, start) {
        start = start.wrapping_add(cr.width);
    }
    lf.at(string, length, start).then(|| start.wrapping_add(lf.width))
}

fn emit_line(destination: &mut IterationDestination, piece: Value, native_exception: *mut c_void) -> RubyResult<()> {
    match destination {
        IterationDestination::Block(block) => {
            block.run(&[piece])?;
        }
        IterationDestination::Array(array) => {
            let mut detail = 0;
            let status = unsafe { nat_rust_collect_array_element(*array, piece, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
    }
    Ok(())
}

fn paragraph_lines(
    destination: &mut IterationDestination, string: *mut c_void, length: usize, chomp: bool,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    let encoding = unsafe { crate::string_object::string_encoding(string) };
    let lf = LineBreak::encoded(encoding, false, native_exception)?;
    let cr = LineBreak::encoded(encoding, true, native_exception)?;
    let mut start = 0;
    let mut search = 0;
    while let Some(first_lf) = find_line_break(string, length, lf.string, lf.width, search) {
        let next = first_lf.wrapping_add(lf.width);
        let Some(second_end) = line_break_end(string, length, next, &lf, &cr) else {
            search = next;
            continue;
        };
        let end = if chomp {
            // Paragraph scanning consumes consecutive carriage returns in
            // pairs. Only an unpaired CR joins the next LF.
            let mut before = first_lf;
            let mut unpaired = false;
            while before.wrapping_sub(start) >= cr.width
                && cr.at(string, length, before.wrapping_sub(cr.width)) {
                before = before.wrapping_sub(cr.width);
                unpaired = !unpaired;
            }
            if unpaired { first_lf.wrapping_sub(cr.width) } else { first_lf }
        } else {
            second_end
        };
        let piece = copy_string_span(string, start, end.wrapping_sub(start), native_exception)?;
        emit_line(destination, piece, native_exception)?;
        start = second_end;
        while let Some(end) = line_break_end(string, length, start, &lf, &cr) {
            start = end;
        }
        search = start;
    }
    if start < length {
        let piece = copy_string_span(string, start, length.wrapping_sub(start), native_exception)?;
        emit_line(destination, piece, native_exception)?;
    }
    Ok(())
}

fn literal_lines(
    destination: &mut IterationDestination, string: *mut c_void, length: usize, separator: *mut c_void,
    width: usize, chomp: bool, cr: Option<LineBreak>, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut start = 0;
    while width != 0 && start < length && unsafe { crate::string_object::string_length_at(separator) } >= width {
        // Ruby retains the width of the separator, but callbacks can replace
        // its contents. Read its live buffer for each search.
        let Some(found) = find_line_break(string, length, separator, width, start) else { break };
        let next = found.wrapping_add(width);
        let mut end = if chomp { found } else { next };
        if let Some(cr) = &cr {
            let mut offset = found;
            let ends_in_lf = unsafe { nat_rust_regexp_quote_character(string, &mut offset) == LF as c_int } && offset == next;
            if !ends_in_lf {
                end = next;
            } else if found.wrapping_sub(start) >= cr.width && cr.at(string, length, found.wrapping_sub(cr.width)) {
                end = found.wrapping_sub(cr.width);
            }
        }
        let piece = copy_string_span(string, start, end.wrapping_sub(start), native_exception)?;
        emit_line(destination, piece, native_exception)?;
        start = next;
    }
    if start < length {
        let piece = copy_string_span(string, start, length.wrapping_sub(start), native_exception)?;
        emit_line(destination, piece, native_exception)?;
    }
    Ok(())
}

/// # Safety
///
/// The native caller keeps the receiver, arguments, optional block, and
/// environment live across Ruby calls. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_lines(
    env: *mut c_void, receiver: *mut c_void, argument: Value, supplied: bool, chomp: Value,
    block: *mut c_void, collect: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if block.is_null() && !collect {
            let status = unsafe {
                nat_rust_string_line_enumerator(env, receiver, argument, supplied, chomp, native_exception, &mut detail)
            };
            return read_value_outcome(status, detail);
        }
        let status = unsafe { nat_rust_chomp_separator(env, argument, supplied, native_exception, &mut detail) };
        let separator = read_value_outcome(status, detail)?;
        let receiver_value = Value::from_bits(receiver as u64);
        let (result, mut destination) = if block.is_null() {
            let (_, array) = ArrayHandle::create(0, native_exception)?;
            (array, IterationDestination::Array(array))
        } else {
            (receiver_value, IterationDestination::Block(unsafe { Block::new(env, block, native_exception) }))
        };
        if separator.is_nil() {
            emit_line(&mut destination, receiver_value, native_exception)?;
            return Ok(result);
        }
        let length = unsafe { crate::string_object::string_length_at(receiver) };
        if length == 0 {
            return Ok(result);
        }
        let snapshot = copy_string_span(receiver, 0, length, native_exception)?;
        let string = snapshot.to_bits() as *mut c_void;
        let separator_string = separator.to_bits() as *mut c_void;
        let width = unsafe { crate::string_object::string_length_at(separator_string) };
        let chomp = chomp.is_truthy();
        if width == 0 {
            paragraph_lines(&mut destination, string, length, chomp, native_exception)?;
        } else {
            let mut offset = 0;
            let newline = unsafe { nat_rust_regexp_quote_character(separator_string, &mut offset) == LF as c_int } && offset == width;
            let encoding = unsafe { crate::string_object::string_encoding(string) };
            let encode = !supplied && newline && !unsafe { nat_rust_regexp_ascii_compatible(encoding) };
            let separator_string = if encode {
                let status = unsafe { nat_rust_encode_line_separator(env, separator, encoding, native_exception, &mut detail) };
                read_value_outcome(status, detail)?.to_bits() as *mut c_void
            } else {
                separator_string
            };
            compatible_string_encoding(env, string, separator_string, native_exception)?;
            let width = unsafe { crate::string_object::string_length_at(separator_string) };
            let cr = if chomp && newline && (!encode || width == 1) {
                Some(LineBreak::encoded(encoding, true, native_exception)?)
            } else {
                None
            };
            literal_lines(&mut destination, string, length, separator_string, width, chomp, cr, native_exception)?;
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn literal_search_offset(
    string: *mut c_void, length: usize, separator: *mut c_void, width: usize, mut offset: usize, reverse: bool,
) -> Option<usize> {
    if width == 0 {
        return Some(offset);
    }
    let limit = length.checked_sub(width)?;
    if !unsafe { nat_rust_string_valid_encoding(separator) } {
        return None;
    }
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let needle = unsafe { crate::string_object::string_bytes_address(separator) };
    if reverse {
        offset = offset.min(limit);
        loop {
            if unsafe {
                memcmp(bytes.add(offset).cast(), needle.cast(), width) == 0
                    && string_char_boundary(string, offset)
                    && string_char_boundary(string, offset.wrapping_add(width))
            } {
                return Some(offset);
            }
            offset = offset.checked_sub(1)?;
        }
    }

    while offset <= limit {
        let start = find_bytes(bytes, length, needle, width, offset)?;
        if unsafe { string_char_boundary(string, start) && string_char_boundary(string, start.wrapping_add(width)) } {
            return Some(start);
        }
        offset = start.wrapping_add(1);
    }
    None
}

fn find_literal(
    env: *mut c_void, string: *mut c_void, separator: *mut c_void, start: usize, reverse: bool,
    native_exception: *mut c_void,
) -> RubyResult<Option<usize>> {
    let length = unsafe { crate::string_object::string_length_at(string) };
    if !reverse && start > length {
        return Ok(None);
    }
    compatible_string_encoding(env, string, separator, native_exception)?;
    let width = unsafe { crate::string_object::string_length_at(separator) };
    Ok(literal_search_offset(string, length, separator, width, start.min(length), reverse))
}

/// # Safety
///
/// The String, argument, and environment must be live across coercion.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_includes(
    env: *mut c_void, string: *mut c_void, argument: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let needle = coerce_string(env, argument, native_exception)?;
        let found = find_literal(env, string, needle, 0, false, native_exception)?;
        Ok(Value::from_bool(found.is_some()))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

enum SplitSeparator {
    Whitespace,
    Characters,
    Literal(*mut c_void),
    Regexp(Value),
}

fn split_separator(env: *mut c_void, mut value: Value, native_exception: *mut c_void) -> RubyResult<SplitSeparator> {
    let mut detail = 0;
    if value.is_nil() {
        let status = unsafe { nat_rust_split_default(env, native_exception, &mut detail) };
        value = read_value_outcome(status, detail)?;
    }
    if value.is_nil() {
        return Ok(SplitSeparator::Whitespace);
    }
    if unsafe { crate::object::is_regexp(value) } {
        return if is_empty_pattern(env, value, native_exception)? {
            Ok(SplitSeparator::Characters)
        } else {
            Ok(SplitSeparator::Regexp(value))
        };
    }
    let status = unsafe { nat_rust_split_separator(env, value, native_exception, &mut detail) };
    let separator = read_outcome(status, detail)? as *mut c_void;
    let status = unsafe { nat_rust_check_string_encoding(env, separator, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    match unsafe { crate::string_object::string_length_at(separator) } {
        0 => Ok(SplitSeparator::Characters),
        1 if unsafe { crate::string_object::string_bytes_address(separator).read() } == b' ' => Ok(SplitSeparator::Whitespace),
        _ => Ok(SplitSeparator::Literal(separator)),
    }
}

struct SplitOutput {
    env: *mut c_void,
    string: *mut c_void,
    shape: StringShape,
    literal_shape: Option<(*mut c_void, StringShape)>,
    destination: IterationDestination,
    native_exception: *mut c_void,
    check_shape: bool,
    trim: bool,
    pending_empty: usize,
    fields_left: usize,
}

impl SplitOutput {
    fn deliver(&mut self, start: usize, end: usize) -> RubyResult<()> {
        let piece = copy_string_span(self.string, start, end.wrapping_sub(start), self.native_exception)?;
        match &mut self.destination {
            IterationDestination::Array(array) => {
                let mut detail = 0;
                let status = unsafe { nat_rust_collect_array_element(*array, piece, self.native_exception, &mut detail) };
                read_outcome(status, detail)?;
            }
            IterationDestination::Block(block) => {
                block.run(&[piece])?;
                if self.check_shape
                    && (self.shape != string_shape(self.string)
                        || self.literal_shape.as_ref().is_some_and(|(string, shape)| *shape != string_shape(*string)))
                {
                    return string_modified(self.env, self.native_exception);
                }
            }
        }
        Ok(())
    }

    fn emit(&mut self, start: usize, end: usize) -> RubyResult<()> {
        if self.trim && start == end {
            self.pending_empty = self.pending_empty.wrapping_add(1);
            return Ok(());
        }
        while self.pending_empty != 0 {
            self.deliver(0, 0)?;
            self.pending_empty = self.pending_empty.wrapping_sub(1);
        }
        self.deliver(start, end)
    }

    fn field(&mut self, start: usize, end: usize) -> RubyResult<()> {
        self.emit(start, end)?;
        self.fields_left = self.fields_left.saturating_sub(1);
        Ok(())
    }
}

fn split_whitespace(output: &mut SplitOutput) -> RubyResult<usize> {
    let (mut start, mut end, mut cursor) = (0, 0, 0);
    let mut skipping = true;
    while cursor < output.shape.length {
        let previous = cursor;
        let space = unsafe { nat_rust_split_space(output.string, &mut cursor) };
        if cursor == previous {
            break;
        }
        if skipping {
            if space {
                start = cursor;
                continue;
            }
            if output.fields_left == 0 {
                break;
            }
            skipping = false;
            end = cursor;
        } else if space {
            output.field(start, end)?;
            start = cursor;
            skipping = true;
        } else {
            end = cursor;
        }
    }
    Ok(start)
}

fn split_characters(output: &mut SplitOutput) -> RubyResult<usize> {
    let mut cursor = 0;
    while cursor < output.shape.length && output.fields_left != 0 {
        let start = cursor;
        if !unsafe { string_next_character(output.string, &mut cursor) } {
            break;
        }
        output.field(start, cursor)?;
    }
    Ok(cursor)
}

fn split_literal(output: &mut SplitOutput, separator: *mut c_void) -> RubyResult<usize> {
    let mut start = 0;
    while start < output.shape.length && output.fields_left != 0 {
        let width = unsafe { crate::string_object::string_length_at(separator) };
        if width == 0 {
            break;
        }
        let Some(found) = find_literal(output.env, output.string, separator, start, false, output.native_exception)? else {
            break;
        };
        output.field(start, found)?;
        start = found.wrapping_add(width);
    }
    Ok(start)
}

fn split_regexp(output: &mut SplitOutput, regexp: Value) -> RubyResult<usize> {
    let mut region = SearchRegion::new(output.env, output.native_exception)?;
    let (mut start, mut cursor) = (0, 0);
    let mut skipped_empty = false;
    while output.fields_left != 0
        && region.search(output.env, regexp, output.string, cursor, output.native_exception)?
    {
        let Some((begin, end)) = region.span(0) else { break };
        if cursor == begin && begin == end {
            if !skipped_empty {
                if cursor == output.shape.length || !unsafe { string_next_character(output.string, &mut cursor) } {
                    break;
                }
                skipped_empty = true;
                continue;
            }
            let mut after_character = start;
            unsafe { string_next_character(output.string, &mut after_character) };
            output.field(start, after_character)?;
            start = cursor;
        } else {
            output.field(start, begin)?;
            start = end;
            cursor = end;
        }
        skipped_empty = false;
        let mut index = 1;
        while index < region.count() {
            if let Some((begin, end)) = region.span(index) {
                output.emit(begin, end)?;
            }
            index = index.wrapping_add(1);
        }
    }
    Ok(start)
}

/// # Safety
///
/// The receiver, operands, environment, and optional block stay live
/// across coercion and callbacks. Both outcome slots are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_split_string(
    env: *mut c_void, string: *mut c_void, separator: Value, limit: Value, has_limit: bool,
    block: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let limit = if has_limit {
            let status = unsafe { nat_rust_split_limit(env, limit, native_exception, &mut detail) };
            read_outcome(status, detail)? as c_int
        } else {
            0
        };
        let separator = if limit == 1 { SplitSeparator::Characters } else { split_separator(env, separator, native_exception)? };
        let literal_shape = if let SplitSeparator::Literal(string) = separator {
            Some((string, string_shape(string)))
        } else {
            None
        };
        let receiver = Value::from_bits(string as u64);
        let shape = string_shape(string);
        let destination = if block.is_null() {
            let (_, array) = ArrayHandle::create(0, native_exception)?;
            IterationDestination::Array(array)
        } else {
            IterationDestination::Block(unsafe { Block::new(env, block, native_exception) })
        };
        let mut output = SplitOutput {
            env, string, shape, literal_shape, destination, native_exception,
            check_shape: limit != 1, trim: limit == 0, pending_empty: 0,
            fields_left: if limit > 1 { (limit as usize).wrapping_sub(1) } else { usize::MAX },
        };
        if output.shape.length != 0 && limit == 1 {
            output.deliver(0, output.shape.length)?;
        } else if output.shape.length != 0 {
            let tail = match separator {
                SplitSeparator::Whitespace => split_whitespace(&mut output)?,
                SplitSeparator::Characters => split_characters(&mut output)?,
                SplitSeparator::Literal(separator) => split_literal(&mut output, separator)?,
                SplitSeparator::Regexp(regexp) => split_regexp(&mut output, regexp)?,
            };
            if has_limit || tail < output.shape.length {
                output.emit(tail, output.shape.length)?;
            }
        }
        match output.destination {
            IterationDestination::Block(_) => Ok(receiver),
            IterationDestination::Array(array) => Ok(array),
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn character_byte_offset(string: *mut c_void, index: usize, clamp: bool) -> Option<usize> {
    let length = unsafe { crate::string_object::string_length_at(string) };
    if index > length {
        return clamp.then_some(length);
    }
    if unsafe { string_single_byte_encoding(string) } {
        return Some(index);
    }
    let mut offset = 0;
    if advance_characters(string, &mut offset, index) { Some(offset) } else { clamp.then_some(length) }
}

fn advance_characters(string: *mut c_void, offset: &mut usize, mut count: usize) -> bool {
    while count != 0 {
        if !unsafe { string_next_character(string, offset) } {
            return false;
        }
        count = count.wrapping_sub(1);
    }
    true
}

fn count_characters_to(string: *mut c_void, offset: &mut usize, limit: usize) -> usize {
    let mut count = 0usize;
    while *offset < limit && unsafe { string_next_character(string, offset) } {
        count = count.wrapping_add(1);
    }
    count
}

pub(crate) fn byte_span_character_count(string: *mut c_void, mut start: usize, end: usize) -> usize {
    if unsafe { string_single_byte_encoding(string) } {
        return end.saturating_sub(start);
    }
    count_characters_to(string, &mut start, end)
}

pub(crate) fn byte_character_index(string: *mut c_void, byte_index: usize) -> usize {
    byte_span_character_count(string, 0, byte_index)
}

/// # Safety
///
/// The caller supplies a live String.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_character_count(string: *mut c_void) -> usize {
    character_count(string)
}

fn character_count(string: *mut c_void) -> usize {
    byte_character_index(string, unsafe { crate::string_object::string_length_at(string) })
}

pub(crate) fn regexp_start_byte(string: *mut c_void, index: i64, clamp: bool) -> Option<usize> {
    let position = if index < 0 {
        resolve_index(character_count(string), index)?
    } else {
        index as usize
    };
    character_byte_offset(string, position, clamp)
}

pub(crate) fn byte_character_span(string: *mut c_void, begin: usize, end: usize) -> (usize, usize) {
    if unsafe { string_single_byte_encoding(string) } {
        return (begin, end);
    }
    let mut cursor = 0;
    let left = count_characters_to(string, &mut cursor, begin);
    let right = if end < begin {
        byte_character_index(string, end)
    } else {
        left.wrapping_add(count_characters_to(string, &mut cursor, end))
    };
    (left, right)
}

/// # Safety
///
/// The caller keeps the environments, receiver and arguments live across coercion and search.
#[no_mangle]
unsafe extern "C" fn nat_rust_index_string(
    env: *mut c_void, caller: *mut c_void, string: *mut c_void, needle: Value, offset: Value,
    supplied: bool, reverse: bool, characters: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let character_count = characters.then(|| character_count(string));
        let requested = if supplied { Some(coerce_string_index(env, offset, native_exception)?) } else { None };
        let length = character_count.unwrap_or_else(|| unsafe { crate::string_object::string_length_at(string) });
        let start = match requested {
            Some(index) if index < 0 => resolve_index(length, index),
            Some(index) if reverse => Some((index as usize).min(length)),
            Some(index) => (index as usize <= length).then_some(index as usize),
            None => Some(if reverse { length } else { 0 }),
        };
        let regexp = unsafe { crate::object::is_regexp(needle) };
        let Some(start) = start else {
            if regexp {
                unsafe { nat_rust_env_set_last_match(caller, Value::NIL) };
            }
            return Ok(Value::NIL);
        };
        if !characters && !unsafe { string_char_boundary(string, start) } {
            return byte_edit_error(env, ByteEditError::Boundary, start as u64, native_exception);
        }

        let byte_index = if regexp {
            let Some(start) = (if characters { character_byte_offset(string, start, reverse) } else { Some(start) }) else {
                unsafe { nat_rust_env_set_last_match(caller, Value::NIL) };
                return Ok(Value::NIL);
            };
            check_search_regexp(env, string, needle, native_exception)?;
            let matched = match_at_byte_offset(env, caller, needle, string, start, reverse, native_exception)?;
            (!matched.is_nil()).then(|| crate::match_data_object::match_byte_span(matched).0)
        } else {
            let separator = coerce_value(env, needle, ValueConversion::StringLiteralError, native_exception)?;
            let separator = separator.to_bits() as *mut c_void;
            let Some(start) = (if characters { character_byte_offset(string, start, reverse) } else { Some(start) }) else {
                return Ok(Value::NIL);
            };
            find_literal(env, string, separator, start, reverse, native_exception)?
        };

        let index = byte_index.map(|index| if characters { byte_character_index(string, index) } else { index });
        Ok(index.map_or(Value::NIL, Value::from_nonnegative_fixnum))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the receiver and argument live through coercion and allocation.
#[no_mangle]
unsafe extern "C" fn nat_rust_partition_string(
    env: *mut c_void, caller: *mut c_void, string: *mut c_void, argument: Value, reverse: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let regexp = unsafe { crate::object::is_regexp(argument) };
        let separator = if regexp { null_mut() } else { coerce_string(env, argument, native_exception)? };
        let length = unsafe { crate::string_object::string_length_at(string) };
        let span = if regexp {
            let status = unsafe { nat_rust_check_string_encoding(env, string, native_exception, &mut detail) };
            read_outcome(status, detail)?;
            let offset = if reverse { length } else { 0 };
            let matched = match_at_byte_offset(env, caller, argument, string, offset, reverse, native_exception)?;
            if matched.is_nil() {
                None
            } else {
                let (begin, end) = crate::match_data_object::match_byte_span(matched);
                Some((begin.min(end), end))
            }
        } else {
            compatible_string_encoding(env, string, separator, native_exception)?;
            let width = unsafe { crate::string_object::string_length_at(separator) };
            let offset = if reverse { length } else { 0 };
            literal_search_offset(string, length, separator, width, offset, reverse)
                .map(|start| (start, start.wrapping_add(width)))
        };

        let (_, result) = ArrayHandle::create(3, native_exception)?;
        let (before, after) = span.unwrap_or(if reverse { (0, 0) } else { (length, length) });
        let prefix = copy_string_span(string, 0, before, native_exception)?;
        let status = unsafe { nat_rust_collect_array_element(result, prefix, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let middle = if span.is_some() && !regexp {
            Value::from_bits(separator as u64)
        } else {
            copy_string_span(string, before, after.wrapping_sub(before), native_exception)?
        };
        let status = unsafe { nat_rust_collect_array_element(result, middle, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let suffix = copy_string_span(string, after, length.wrapping_sub(after), native_exception)?;
        let status = unsafe { nat_rust_collect_array_element(result, suffix, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep this in sync with TrimSide in string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum TrimSide {
    Both,
    Left,
    Right,
}

extern "C" {
}

// Callers resolve the span against the live contents. The in-place callers
// also check that the receiver is writable before applying the edit.
fn apply_string_trim(
    string: *mut c_void, start: usize, length: usize, inplace: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if !inplace {
        return copy_string_span(string, start, length, native_exception);
    }
    unsafe {
        if start != 0 && length != 0 {
            let bytes = crate::string_object::string_bytes_address(string);
            memmove(bytes.cast_mut().cast(), bytes.add(start).cast(), length);
        }
        nat_rust_truncate_string(string, length);
    }
    Ok(Value::from_bits(string as u64))
}

fn trim_boundary(
    env: *mut c_void, string: *mut c_void, mut offset: usize, limit: usize, reverse: bool,
    native_exception: *mut c_void,
) -> RubyResult<usize> {
    while offset != limit {
        let mut next = offset;
        let mut detail = 0;
        let status = unsafe {
            nat_rust_string_trim_codepoint(env, string, &mut next, reverse, native_exception, &mut detail)
        };
        let codepoint = read_outcome(status, detail)?;
        if !matches!(codepoint, 0 | 9..=13 | 32) {
            break;
        }
        offset = next;
    }
    Ok(offset)
}

/// # Safety
///
/// The native caller supplies a live environment and string and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_trim_string(
    env: *mut c_void, string: *mut c_void, side: TrimSide, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let right = !matches!(side, TrimSide::Left);
        let status = unsafe {
            nat_rust_prepare_string_trim(env, string, right, inplace, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        let length = unsafe { crate::string_object::string_length_at(string) };
        let start = if matches!(side, TrimSide::Right) {
            0
        } else {
            trim_boundary(env, string, 0, length, false, native_exception)?
        };
        let end = if right && start != length {
            let status = unsafe { nat_rust_validate_string_trim_end(env, string, native_exception, &mut detail) };
            read_outcome(status, detail)?;
            trim_boundary(env, string, length, start, true, native_exception)?
        } else {
            length
        };
        if inplace && start == 0 && end == length {
            return Ok(Value::NIL);
        }
        apply_string_trim(string, start, end.wrapping_sub(start), inplace, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
    fn memcmp(left: *const c_void, right: *const c_void, length: usize) -> c_int;
}

const LF: u64 = 10;
const CR: u64 = 13;

// The caller checks that the nonempty affix fits before borrowing the bytes.
fn matches_affix(
    string: *mut c_void, affix: *mut c_void, start: usize, length: usize, boundary: usize,
) -> bool {
    unsafe {
        memcmp(crate::string_object::string_bytes_address(string).add(start).cast(), crate::string_object::string_bytes_address(affix).cast(), length) == 0
            && string_char_boundary(string, boundary)
    }
}

fn literal_affix_matches(string: *mut c_void, affix: *mut c_void, length: usize, width: usize, suffix: bool) -> bool {
    if width == 0 {
        return true;
    }
    let Some(remaining) = length.checked_sub(width) else {
        return false;
    };
    let (start, boundary) = if suffix { (remaining, remaining) } else { (0, width) };
    matches_affix(string, affix, start, width, boundary)
}

/// # Safety
///
/// The string, argument frame, and environments must stay live during coercion
/// and any regexp match. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_has_string_affix(
    env: *mut c_void, caller: *mut c_void, string: *mut c_void, args: *const c_void,
    count: usize, suffix: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let matched = if !suffix && unsafe { crate::object::is_regexp(argument) } {
                check_search_regexp(env, string, argument, native_exception)?;
                match_at_start(env, caller, argument, string, native_exception)?
            } else {
                let affix = coerce_string(env, argument, native_exception)?;
                compatible_string_encoding(env, string, affix, native_exception)?;
                let length = unsafe { crate::string_object::string_length_at(string) };
                let width = unsafe { crate::string_object::string_length_at(affix) };
                literal_affix_matches(string, affix, length, width, suffix)
            };
            if matched {
                return Ok(Value::from_bool(true));
            }
            index = index.wrapping_add(1);
        }
        Ok(Value::from_bool(false))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn previous_codepoint(string: *mut c_void, mut end: usize) -> (u64, usize) {
    let codepoint = unsafe { previous_string_codepoint(string, &mut end) };
    (codepoint as u64, end)
}

fn include_preceding_cr(string: *mut c_void, start_of_lf: usize) -> usize {
    if start_of_lf == 0 {
        return 0;
    }
    let (previous, start) = previous_codepoint(string, start_of_lf);
    if previous == CR { start } else { start_of_lf }
}

fn chomp_newline(string: *mut c_void, mut end: usize, paragraph: bool) -> usize {
    while end != 0 {
        let (last, start) = previous_codepoint(string, end);
        match last {
            CR if !paragraph => return start,
            LF => end = include_preceding_cr(string, start),
            _ => break,
        }
        if !paragraph {
            break;
        }
    }
    end
}

fn chomp_end(
    env: *mut c_void, string: *mut c_void, length: usize, separator: Value,
    native_exception: *mut c_void,
) -> RubyResult<usize> {
    if length == 0 || separator.is_nil() {
        return Ok(length);
    }
    let separator = separator.to_bits() as *mut c_void;
    let separator_length = unsafe { crate::string_object::string_length_at(separator) };
    if separator_length > length {
        return Ok(length);
    }
    if separator_length == 0 {
        return Ok(chomp_newline(string, length, true));
    }
    if previous_codepoint(separator, separator_length) == (LF, 0) {
        return Ok(chomp_newline(string, length, false));
    }

    let mut detail = 0;
    let status = unsafe {
        nat_rust_validate_string_affix(env, string, separator, true, native_exception, &mut detail)
    };
    if !read_value_outcome(status, detail)?.is_truthy() {
        return Ok(length);
    }
    let suffix = length.wrapping_sub(separator_length);
    Ok(if matches_affix(string, separator, suffix, separator_length, suffix) { suffix } else { length })
}

/// # Safety
///
/// The native caller supplies a live environment, string, separator, and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_remove_string_end(
    env: *mut c_void, string: *mut c_void, argument: Value, supplied: bool, chop: bool, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if inplace {
            let status = unsafe {
                nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        let separator = if chop {
            Value::NIL
        } else {
            let status = unsafe {
                nat_rust_chomp_separator(env, argument, supplied, native_exception, &mut detail)
            };
            read_value_outcome(status, detail)?
        };
        // Separator coercion can call Ruby and replace the receiver's bytes.
        let length = unsafe { crate::string_object::string_length_at(string) };
        let end = if !chop {
            chomp_end(env, string, length, separator, native_exception)?
        } else if length == 0 {
            0
        } else {
            let (last, start) = previous_codepoint(string, length);
            if last == LF { include_preceding_cr(string, start) } else { start }
        };
        if inplace && end == length {
            return Ok(Value::NIL);
        }
        if inplace && !chop {
            // Coercion can freeze the receiver before the suffix is removed.
            let status = unsafe {
                nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        apply_string_trim(string, 0, end, inplace, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The native caller supplies a live environment, string, argument, and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_delete_string_affix(
    env: *mut c_void, string: *mut c_void, argument: Value, suffix: bool, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if inplace {
            let status = unsafe {
                nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        let affix = coerce_string(env, argument, native_exception)?;
        let status = unsafe {
            nat_rust_validate_string_affix(env, string, affix, suffix, native_exception, &mut detail)
        };
        let valid = read_value_outcome(status, detail)?.is_truthy();
        let length = unsafe { crate::string_object::string_length_at(string) };
        let affix_length = unsafe { crate::string_object::string_length_at(affix) };
        let mut start = 0;
        let mut retained = length;
        if valid && literal_affix_matches(string, affix, length, affix_length, suffix) {
            start = if suffix { 0 } else { affix_length };
            retained = length.wrapping_sub(affix_length);
        }
        if inplace {
            if retained == length {
                return Ok(Value::NIL);
            }
            // The conversion may have frozen the receiver.
            let status = unsafe {
                nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail)
            };
            read_outcome(status, detail)?;
        }
        apply_string_trim(string, start, retained, inplace, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep this in sync with ByteSliceRange in string_object.cpp.
#[repr(C)]
struct ByteSliceRange {
    begin: Value,
    end: Value,
    exclude_end: bool,
}

extern "C" {
}

pub(crate) fn range_endpoints(value: Value) -> Option<(Value, Value, bool)> {
    let mut range = ByteSliceRange { begin: Value::NIL, end: Value::NIL, exclude_end: false };
    unsafe { nat_rust_string_byteslice_range(value, &mut range) }
        .then_some((range.begin, range.end, range.exclude_end))
}

pub(crate) fn coerce_string_index(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    if let Some(integer) = value.as_fixnum() {
        return Ok(integer);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_coerce_string_index(env, value, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? as i64)
}

fn coerce_string(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    Ok(coerce_value(env, value, ValueConversion::String, native_exception)?.to_bits() as *mut c_void)
}

fn slice_start(size: usize, index: i64, allow_end: bool) -> Option<usize> {
    if allow_end && index == size as i64 { Some(size) } else { resolve_index(size, index) }
}

fn character_range(
    env: *mut c_void, size: usize, (begin, end, exclusive): (Value, Value, bool), native_exception: *mut c_void,
) -> RubyResult<Option<(usize, usize)>> {
    let begin = if begin.is_nil() { 0 } else { coerce_string_index(env, begin, native_exception)? };
    let endless = end.is_nil();
    let end = if endless { -1 } else { coerce_string_index(env, end, native_exception)? };
    let Some(start) = slice_start(size, begin, true) else { return Ok(None) };
    let width = range_width(size, start as i64, end, !exclusive || endless);
    Ok(Some((start, width as usize)))
}

fn character_slice_span(string: *mut c_void, start: usize, count: usize, allow_end: bool) -> Option<(usize, usize)> {
    let begin = character_byte_offset(string, start, false)?;
    let length = unsafe { crate::string_object::string_length_at(string) };
    if begin == length && !allow_end {
        return None;
    }
    let remaining = length.wrapping_sub(begin);
    let width = if unsafe { string_single_byte_encoding(string) } || count >= remaining {
        count.min(remaining)
    } else {
        let mut end = begin;
        advance_characters(string, &mut end, count);
        end.wrapping_sub(begin)
    };
    Some((begin, width))
}

fn assert_string_editable(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

// No Ruby calls occur between resolving the live span and removing it.
fn remove_string_span(string: *mut c_void, start: usize, width: usize) {
    if width == 0 {
        return;
    }
    unsafe {
        let length = crate::string_object::string_length_at(string);
        let end = start.wrapping_add(width);
        let bytes = crate::string_object::string_bytes_address(string);
        memmove(bytes.add(start).cast_mut().cast(), bytes.add(end).cast(), length.wrapping_sub(end));
        nat_rust_truncate_string(string, length.wrapping_sub(width));
    }
}

fn copy_string_slice(
    env: *mut c_void, string: *mut c_void, span: Option<(usize, usize)>, remove: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let Some((start, width)) = span else { return Ok(Value::NIL) };
    if remove && width != 0 && unsafe { nat_rust_value_is_frozen(Value::from_bits(string as u64)) } {
        assert_string_editable(env, string, native_exception)?;
    }
    let result = copy_string_span(string, start, width, native_exception)?;
    if remove {
        remove_string_span(string, start, width);
    }
    Ok(result)
}

pub(crate) fn slice_string(
    env: *mut c_void, string: *mut c_void, index: Value, count: Option<Value>, remove: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if remove {
        assert_string_editable(env, string, native_exception)?;
    }
    if unsafe { crate::object::is_regexp(index) } {
        let matched = regexp_match(
            env, unsafe { caller_environment(env) }, index, Value::from_bits(string as u64),
            None, MatchOperation::Match, null_mut(), native_exception,
        )?;
        if matched.is_nil() {
            return Ok(matched);
        }
        if remove {
            let CaptureSpan::Matched(start, width) = lookup_capture_span(env, matched, count, native_exception)? else {
                return Ok(Value::NIL);
            };
            // The capture key may run Ruby and resize the receiver.
            let length = unsafe { crate::string_object::string_length_at(string) };
            let span = length.checked_sub(start).map(|remaining| (start, width.min(remaining)));
            return copy_string_slice(env, string, span, true, native_exception);
        }
        return if let Some(key) = count {
            lookup_capture(env, matched, key, native_exception)
        } else {
            capture(matched.to_bits() as *const c_void, 0, native_exception)
        };
    }

    if count.is_none() {
        if let Some(range) = range_endpoints(index) {
            // Normalize both endpoints against the character count before coercion.
            let Some((start, width)) = character_range(env, character_count(string), range, native_exception)? else {
                return Ok(Value::NIL);
            };
            let span = character_slice_span(string, start, width, true);
            return copy_string_slice(env, string, span, remove, native_exception);
        }
        if unsafe { crate::object::is_string(index) } {
            let needle = index.to_bits() as *mut c_void;
            let width = unsafe { crate::string_object::string_length_at(needle) };
            let start = if width == 0 { Some(0) } else { find_literal(env, string, needle, 0, false, native_exception)? };
            let Some(start) = start else { return Ok(Value::NIL) };
            let result = copy_string_span(needle, 0, width, native_exception)?;
            if remove {
                remove_string_span(string, start, width);
            }
            return Ok(result);
        }
    }

    let index = coerce_string_index(env, index, native_exception)?;
    let (width, allow_end) = if let Some(count) = count {
        let count = coerce_string_index(env, count, native_exception)?;
        if count < 0 {
            return Ok(Value::NIL);
        }
        (count as usize, true)
    } else {
        (1, false)
    };
    let start = if index >= 0 {
        index as usize
    } else {
        let Some(start) = resolve_index(character_count(string), index) else { return Ok(Value::NIL) };
        start
    };
    let span = character_slice_span(string, start, width, allow_end);
    copy_string_slice(env, string, span, remove, native_exception)
}

/// # Safety
///
/// The environment, receiver and arguments must be live across coercion and
/// allocation. Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_slice_string(
    env: *mut c_void, string: *mut c_void, index: Value, count: Value, supplied: bool, remove: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = slice_string(env, string, index, supplied.then_some(count), remove, native_exception);
    unsafe { write_value_outcome(result, payload) }
}

fn byteslice_bounds(
    env: *mut c_void, string: *mut c_void, index: Value, count: Option<Value>,
    native_exception: *mut c_void,
) -> RubyResult<Option<(usize, usize)>> {
    let mut range = ByteSliceRange { begin: Value::NIL, end: Value::NIL, exclude_end: false };
    if count.is_none() && unsafe { nat_rust_string_byteslice_range(index, &mut range) } {
        // Range bounds are normalized against the original length, even if
        // converting an endpoint changes the string.
        let size = unsafe { crate::string_object::string_length_at(string) };
        let begin = if range.begin.is_nil() { 0 } else { coerce_string_index(env, range.begin, native_exception)? };
        let end = if range.end.is_nil() { -1 } else { coerce_string_index(env, range.end, native_exception)? };
        let Some(start) = slice_start(size, begin, true) else { return Ok(None) };
        let width = range_width(size, start as i64, end, range.end.is_nil() || !range.exclude_end);
        let width = (width as usize).min(size.wrapping_sub(start));
        let current_size = unsafe { crate::string_object::string_length_at(string) };
        return if start <= current_size {
            Ok(Some((start, width.min(current_size.wrapping_sub(start)))))
        } else {
            Ok(None)
        };
    }

    let start = coerce_string_index(env, index, native_exception)?;
    let (width, allow_end) = if let Some(count) = count {
        let count = coerce_string_index(env, count, native_exception)?;
        if count < 0 {
            return Ok(None);
        }
        (count as usize, true)
    } else {
        (1, false)
    };
    let size = unsafe { crate::string_object::string_length_at(string) };
    Ok(slice_start(size, start, allow_end).map(|start| (start, width.min(size.wrapping_sub(start)))))
}

/// # Safety
///
/// The native caller supplies a live environment, receiver, arguments, and outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_byteslice(
    env: *mut c_void, string: *mut c_void, index: Value, count: Value, has_count: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let bounds = byteslice_bounds(env, string, index, has_count.then_some(count), native_exception)?;
        let Some((start, length)) = bounds else { return Ok(Value::NIL) };
        copy_string_span(string, start, length, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep this in sync with ByteEditError in string_object.cpp.
enum ByteEditError {
    Arity,
    RangeType,
    RangeBounds,
    Index,
    Length,
    Boundary,
    RegexpMiss,
    RegexpIndex,
    RegexpUnmatched,
    StringMiss,
}

extern "C" {
    fn abort() -> !;
}

struct ByteSpan {
    bytes: *const u8,
    length: usize,
}

unsafe extern "C" fn write_string_parts<const N: usize>(context: *const c_void, mut output: *mut u8) {
    for part in unsafe { &*context.cast::<[ByteSpan; N]>() } {
        if part.length != 0 {
            unsafe {
                memcpy(output.cast(), part.bytes.cast(), part.length);
                output = output.add(part.length);
            }
        }
    }
}

// Both spans have already been checked against the live strings.
fn splice_string_bytes(
    env: *mut c_void, string: *mut c_void, target: (usize, usize),
    replacement: *mut c_void, source: (usize, usize), native_exception: *mut c_void,
) -> RubyResult<Value> {
    // Argument coercion may have frozen the receiver since the first check.
    if unsafe { nat_rust_value_is_frozen(Value::from_bits(string as u64)) } {
        assert_string_editable(env, string, native_exception)?;
    }
    let encoding = compatible_string_encoding(env, string, replacement, native_exception)?;
    let (start, count) = target;
    let (source_start, source_count) = source;
    let length = unsafe { crate::string_object::string_length_at(string) };
    let size = joined_string_size(env, length.wrapping_sub(count), source_count, native_exception)?;
    let tail = start.wrapping_add(count);
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    // The bridge allocates only native memory and commits after the copy.
    // Both source buffers stay valid, including when they are the same buffer.
    let parts = [
        ByteSpan { bytes, length: start },
        ByteSpan { bytes: unsafe { crate::string_object::string_bytes_address(replacement).add(source_start) }, length: source_count },
        ByteSpan { bytes: unsafe { bytes.add(tail) }, length: length.wrapping_sub(tail) },
    ];
    install_string_parts(string, encoding, size, 0, &parts, native_exception)
}

fn install_string_parts<const N: usize>(
    string: *mut c_void, encoding: *mut c_void, size: usize, capacity: usize,
    parts: &[ByteSpan; N], native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_write_string_buffer(
            string, encoding, size, capacity, (parts as *const [ByteSpan; N]).cast(), write_string_parts::<N>,
            native_exception, &mut detail,
        )
    };
    read_value_outcome(status, detail)
}

// Encoding.find, with an unset default internal meaning BINARY.
pub(crate) fn resolve_string_encoding(env: *mut c_void, encoding: Value, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    let found = crate::encoding::find_encoding(env, encoding, native_exception)?;
    if found.is_nil() {
        return Ok(unsafe { nat_rust_binary_encoding() });
    }
    Ok(found.to_bits() as *mut c_void)
}

/// # Safety
///
/// The caller keeps the environment, receiver and arguments live through
/// coercion and supplies both writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_initialize_string(
    env: *mut c_void, receiver: *mut c_void, source: Value, has_source: bool,
    encoding: Value, capacity: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let result = Value::from_bits(receiver as u64);
        if !has_source && encoding.is_nil() && capacity.is_nil() {
            return Ok(result);
        }

        assert_string_editable(env, receiver, native_exception)?;
        let source = if has_source { coerce_string(env, source, native_exception)? } else { receiver };
        let reserve = !capacity.is_nil();
        let capacity = if reserve { coerce_string_index(env, capacity, native_exception)?.max(0) as usize } else { 0 };
        if capacity > MAX_STRING_BYTES {
            return string_build_error(env, StringBuildError::TooLarge, native_exception);
        }

        let encoding = if encoding.is_nil() {
            unsafe { crate::string_object::string_encoding(source) }
        } else {
            resolve_string_encoding(env, encoding, native_exception)?
        };
        if unsafe { nat_rust_value_is_frozen(result) } {
            assert_string_editable(env, receiver, native_exception)?;
        }

        let length = if has_source || !reserve { unsafe { crate::string_object::string_length_at(source) } } else { 0 };
        let part = ByteSpan { bytes: unsafe { crate::string_object::string_bytes_address(source) }, length };
        install_string_parts(receiver, encoding, length, capacity, &[part], native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the environment, receiver and argument live through
/// coercion and supplies both writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_replace_string(
    env: *mut c_void, receiver: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        assert_string_editable(env, receiver, native_exception)?;
        let source = coerce_string(env, source, native_exception)?;
        let result = Value::from_bits(receiver as u64);
        if unsafe { nat_rust_value_is_frozen(result) } {
            assert_string_editable(env, receiver, native_exception)?;
        }
        if receiver == source {
            return Ok(result);
        }

        let encoding = unsafe { crate::string_object::string_encoding(source) };
        let length = unsafe { crate::string_object::string_length_at(source) };
        let part = ByteSpan { bytes: unsafe { crate::string_object::string_bytes_address(source) }, length };
        install_string_parts(receiver, encoding, length, 0, &[part], native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and receiver must be live and both outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_clear_string(
    env: *mut c_void, receiver: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        assert_string_editable(env, receiver, native_exception)?;
        unsafe { nat_rust_truncate_string(receiver, 0) };
        Ok(Value::from_bits(receiver as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps both values and the environment live through coercion.
#[no_mangle]
unsafe extern "C" fn nat_rust_force_string_encoding(
    env: *mut c_void, receiver: *mut c_void, encoding: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        assert_string_editable(env, receiver, native_exception)?;
        let encoding = resolve_string_encoding(env, encoding, native_exception)?;
        let result = Value::from_bits(receiver as u64);
        if unsafe { nat_rust_value_is_frozen(result) } {
            assert_string_editable(env, receiver, native_exception)?;
        }
        unsafe { nat_rust_set_string_encoding(receiver, encoding) };
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller supplies a live String.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_string_ascii_only(string: *mut c_void) -> bool {
    if !unsafe { nat_rust_regexp_ascii_compatible(crate::string_object::string_encoding(string)) } {
        return false;
    }
    let length = unsafe { crate::string_object::string_length_at(string) };
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let mut offset = 0;
    while offset < length {
        if !unsafe { bytes.add(offset).read() }.is_ascii() {
            return false;
        }
        offset = offset.wrapping_add(1);
    }
    true
}

// Keep these values in sync with StringObject::Validity.
const VALIDITY_UNKNOWN: c_int = 0;
const VALIDITY_VALID: c_int = 1;
const VALIDITY_INVALID: c_int = 2;

/// # Safety
///
/// The caller supplies a live String and its writable encoding cache.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_encoding_validity(string: *const c_void, cache: *mut c_int) -> bool {
    let state = unsafe { cache.read() };
    if state != VALIDITY_UNKNOWN {
        return state == VALIDITY_VALID;
    }
    let valid = unsafe { nat_rust_check_string_encoding_validity(string) };
    unsafe { cache.write(if valid { VALIDITY_VALID } else { VALIDITY_INVALID }) };
    valid
}

/// # Safety
///
/// The caller keeps the receiver live through copying and supplies writable
/// outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_binary_string(
    receiver: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let encoding = unsafe { nat_rust_binary_encoding() };
    let length = unsafe { crate::string_object::string_length_at(receiver) };
    let outcome = copy_encoded_span(receiver, encoding, 0, length, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The environment and String must stay live through copying. Both outcome
/// slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_unary_string(
    env: *mut c_void, string: Value, freeze: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let frozen = unsafe { nat_rust_value_is_frozen(string) };
        let should_copy = if freeze {
            !frozen
        } else {
            frozen || unsafe { crate::string_object::string_is_chilled(string.to_bits() as *const c_void) }
        };
        if !should_copy {
            return Ok(string);
        }
        let copy = unsafe { duplicate_value(env, string, native_exception) }?;
        if freeze {
            unsafe { nat_rust_freeze_value(copy) };
        }
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

fn check_numeric_encoding(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void) -> RubyResult<()> {
    if unsafe { nat_rust_regexp_ascii_compatible(crate::string_object::string_encoding(string)) } {
        return Ok(());
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_require_ascii_numeric_encoding(env, string, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn integer_option(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<c_int> {
    if let Some(number) = value.as_fixnum().and_then(|number| c_int::try_from(number).ok()) {
        return Ok(number);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_string_integer_int(env, value, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? as c_int)
}

fn numeric_space(byte: u8) -> bool {
    matches!(byte, 9..=13 | b' ')
}

fn digit_value(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some(u32::from(byte.wrapping_sub(b'0'))),
        b'a'..=b'z' => Some(u32::from(byte.wrapping_sub(b'a')).wrapping_add(10)),
        b'A'..=b'Z' => Some(u32::from(byte.wrapping_sub(b'A')).wrapping_add(10)),
        _ => None,
    }
}

fn integer_base(first: u8, next: u8, base: u32, fallback: u32) -> (u32, usize) {
    if first == b'0' {
        let prefix = match next.to_ascii_lowercase() {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            b'd' => 10,
            _ => 0,
        };
        if prefix != 0 && (base == 0 || base == prefix) {
            return (prefix, 2);
        }
        if base == 0 {
            return (8, 0);
        }
    }
    (if base == 0 { fallback } else { base }, 0)
}

fn parse_integer_bytes(
    env: *mut c_void, string: *mut c_void, base: u32, fallback: u32, strict: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let length = unsafe { crate::string_object::string_length_at(string) };
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    // NUL acts as a non-digit, with a distinct end check for strict parsing.
    let byte = |offset: usize| if offset < length { unsafe { bytes.add(offset).read() } } else { 0 };
    let invalid = if strict { Value::NIL } else { Value::from_fixnum(0) };
    let mut offset = 0;
    while numeric_space(byte(offset)) {
        offset = offset.wrapping_add(1);
    }

    let negative = byte(offset) == b'-';
    if negative || byte(offset) == b'+' {
        offset = offset.wrapping_add(1);
    }
    let (base, skip) = integer_base(byte(offset), byte(offset.wrapping_add(1)), base, fallback);
    if !(2..=36).contains(&base) {
        use crate::errors::Part;
        return crate::errors::raise(env, c"ArgumentError", &[Part::Text(b"invalid radix "), Part::Integer(base as i64)], native_exception);
    }
    offset = offset.wrapping_add(skip);
    let start = offset;
    let limit = (i64::MAX as u64 >> 1).wrapping_add(u64::from(negative));
    let mut magnitude = Some(0u64);
    let mut digits = 0usize;
    let mut last_was_digit = false;
    loop {
        let current = byte(offset);
        if current == b'_' && last_was_digit {
            last_was_digit = false;
        } else if let Some(digit) = digit_value(current).filter(|&digit| digit < base) {
            last_was_digit = true;
            digits = digits.wrapping_add(1);
            magnitude = magnitude.and_then(|number| number.checked_mul(u64::from(base)))
                .and_then(|number| number.checked_add(u64::from(digit))).filter(|&number| number <= limit);
        } else {
            break;
        }
        offset = offset.wrapping_add(1);
    }

    if digits == 0 {
        return Ok(invalid);
    }
    let end = offset;
    if strict {
        if !last_was_digit {
            return Ok(invalid);
        }
        while numeric_space(byte(offset)) {
            offset = offset.wrapping_add(1);
        }
        if offset != length {
            return Ok(invalid);
        }
    }

    if let Some(number) = magnitude {
        let number = number as i64;
        return Ok(Value::from_fixnum(if negative { number.wrapping_neg() } else { number }));
    }

    box_normalized_integer(string, (start, end), digits, negative, base, native_exception)
}

fn box_normalized_integer(
    string: *mut c_void, (start, end): (usize, usize), digits: usize, negative: bool, base: u32,
    native_exception: *mut c_void,
) -> RubyResult<Value> {
    let encoding = unsafe { nat_rust_binary_encoding() };
    let (buffer, mut output) = allocate_sized_string(digits.wrapping_add(usize::from(negative)), encoding, native_exception)?;
    if negative {
        unsafe {
            output.write(b'-');
            output = output.add(1);
        }
    }
    // Reacquire the string buffer after allocation.
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let mut offset = start;
    while offset < end {
        let digit = unsafe { bytes.add(offset).read() };
        if !matches!(digit, b'_' | b'.') {
            unsafe {
                output.write(digit);
                output = output.add(1);
            }
        }
        offset = offset.wrapping_add(1);
    }
    let _ = native_exception;
    let text = unsafe { string_bytes_address(buffer.to_bits() as *mut c_void) };
    Ok(crate::bignum::Owned::parse(text.cast(), base as c_int).into_value())
}

/// # Safety
///
/// The environment, String, optional radix and outcome slots must be live.
#[no_mangle]
unsafe extern "C" fn nat_rust_parse_string_integer(
    env: *mut c_void, string: *mut c_void, base: c_int, fallback: c_int, radix: Value, supplied: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        check_numeric_encoding(env, string, native_exception)?;
        let base = if supplied { integer_option(env, radix, native_exception)? } else { base };
        if base != 0 && !(2..=36).contains(&base) {
            use crate::errors::Part;
            return crate::errors::raise(env, c"ArgumentError", &[Part::Text(b"invalid radix "), Part::Integer(base as i64)], native_exception);
        }
        check_numeric_encoding(env, string, native_exception)?;
        parse_integer_bytes(env, string, base as u32, fallback as u32, false, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn parse_integer(
    env: *mut c_void, input: Value, radix: c_int, raise: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let string = input.to_bits() as *mut c_void;
    check_numeric_encoding(env, string, native_exception)?;
    // A negative radix recognizes prefixes and supplies the fallback for
    // unprefixed numbers. Like a radix of zero, -1 defaults to decimal.
    let base = radix.max(0) as u32;
    let fallback = if radix < -1 { radix.unsigned_abs() } else { 10 };
    let result = parse_integer_bytes(env, string, base, fallback, true, native_exception)?;
    if result.is_nil() {
        return numeric_parse_error(env, input, NumericParseError::InvalidInteger, raise, native_exception);
    }
    Ok(result)
}

/// # Safety
///
/// The environment, String, optional width and outcome slots must be live.
#[no_mangle]
unsafe extern "C" fn nat_rust_sum_string_bytes(
    env: *mut c_void, string: *mut c_void, bits: Value, supplied: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let bits = if supplied { integer_option(env, bits, native_exception)? } else { 16 };
        let length = unsafe { crate::string_object::string_length_at(string) };
        let bytes = unsafe { crate::string_object::string_bytes_address(string) };
        let mut sum = 0u128;
        let mut offset = 0;
        while offset < length {
            sum = sum.wrapping_add(u128::from(unsafe { bytes.add(offset).read() }));
            offset = offset.wrapping_add(1);
        }
        if (1..128).contains(&bits) {
            let mut mask = 0u128;
            let mut remaining = bits;
            while remaining != 0 {
                mask = mask.wrapping_mul(2) | 1;
                remaining = remaining.wrapping_sub(1);
            }
            sum &= mask;
        }
        if sum <= (i64::MAX as u128 >> 1) {
            return Ok(Value::from_fixnum(sum as i64));
        }
        let words = [sum as u32, (sum >> 32) as u32, (sum >> 64) as u32, (sum >> 96) as u32];
        Ok(crate::bignum::Owned::from_words(words.as_ptr(), words.len(), false).into_value())
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

struct NumericText {
    bytes: *const u8,
    length: usize,
    offset: usize,
    separates_digits: bool,
}

impl NumericText {
    fn byte_at(&self, offset: usize) -> u8 {
        if offset < self.length { unsafe { self.bytes.add(offset).read() } } else { 0 }
    }

    fn current(&self) -> u8 {
        self.byte_at(self.offset)
    }

    fn skip_space(&mut self) {
        while numeric_space(self.current()) {
            self.offset = self.offset.wrapping_add(1);
        }
    }

    fn skip_sign(&mut self) -> bool {
        if matches!(self.current(), b'+' | b'-') {
            self.offset = self.offset.wrapping_add(1);
            return true;
        }
        false
    }

    fn scan_digits(&mut self, base: u32) -> usize {
        let mut digits = 0usize;
        let is_digit = |byte| digit_value(byte).is_some_and(|digit| digit < base);
        while is_digit(self.current()) {
            digits = digits.wrapping_add(1);
            self.offset = self.offset.wrapping_add(1);
            if self.current() == b'_' && is_digit(self.byte_at(self.offset.wrapping_add(1))) {
                self.separates_digits = true;
                self.offset = self.offset.wrapping_add(1);
            }
        }
        digits
    }

    fn scan_float(&mut self, strict: bool) -> Option<(usize, usize)> {
        self.skip_space();
        let start = self.offset;
        let signed = self.skip_sign();
        // Prefix conversion recognizes hexadecimal input only after a sign.
        let hex = (strict || signed) && self.current() == b'0'
            && matches!(self.byte_at(self.offset.wrapping_add(1)), b'x' | b'X');
        let base = if hex {
            self.offset = self.offset.wrapping_add(2);
            16
        } else {
            10
        };

        let whole = self.scan_digits(base) != 0;
        let fraction = if self.current() == b'.' {
            self.offset = self.offset.wrapping_add(1);
            self.scan_digits(base) != 0
        } else {
            false
        };
        if !whole && !fraction {
            return None;
        }

        let exponent = if hex { b'p' } else { b'e' };
        if self.current().to_ascii_lowercase() == exponent {
            let before_exponent = self.offset;
            self.offset = self.offset.wrapping_add(1);
            self.skip_sign();
            if self.scan_digits(10) == 0 {
                if hex || strict {
                    return None;
                }
                self.offset = before_exponent;
            }
        }
        let end = self.offset;
        if strict {
            self.skip_space();
            if self.offset != self.length {
                return None;
            }
        }
        Some((start, end))
    }
}

fn normalize_float_text(bytes: *const u8, start: usize, end: usize, mut output: *mut u8) {
    let mut offset = start;
    while offset < end {
        let byte = unsafe { bytes.add(offset).read() };
        if byte != b'_' {
            unsafe {
                output.write(byte);
                output = output.add(1);
            }
        }
        offset = offset.wrapping_add(1);
    }
    unsafe { output.write(0) };
}

fn box_float_text(text: *const u8, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_box_string_float(text, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

fn box_float_span(text: &NumericText, (start, end): (usize, usize), native_exception: *mut c_void) -> RubyResult<Value> {
    if !text.separates_digits && end == text.length {
        return box_float_text(unsafe { text.bytes.add(start) }, native_exception);
    }

    let mut scratch = [0u8; 128];
    let length = end.wrapping_sub(start);
    if length < scratch.len() {
        normalize_float_text(text.bytes, start, end, scratch.as_mut_ptr());
        return box_float_text(scratch.as_ptr(), native_exception);
    }

    let output = unsafe { realloc(null_mut(), length.wrapping_add(1)) };
    if output.is_null() {
        unsafe { abort() };
    }
    normalize_float_text(text.bytes, start, end, output.cast());
    let result = box_float_text(output.cast(), native_exception);
    unsafe { free(output) };
    result
}

pub(crate) fn parse_float(
    env: *mut c_void, input: Value, strict: bool, raise: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let string = input.to_bits() as *mut c_void;
    check_numeric_encoding(env, string, native_exception)?;
    let mut text = NumericText {
        bytes: unsafe { crate::string_object::string_bytes_address(string) },
        length: unsafe { crate::string_object::string_length_at(string) },
        offset: 0,
        separates_digits: false,
    };
    if strict && !unsafe { memchr(text.bytes.cast(), 0, text.length) }.is_null() {
        return numeric_parse_error(env, input, NumericParseError::FloatNull, raise, native_exception);
    }
    let Some(span) = text.scan_float(strict) else {
        return if strict {
            numeric_parse_error(env, input, NumericParseError::InvalidFloat, raise, native_exception)
        } else {
            box_float(0.0, native_exception)
        };
    };
    box_float_span(&text, span, native_exception)
}

/// # Safety
/// The environment, receiver and both writable outcome slots must be live.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_to_float(
    env: *mut c_void, input: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(parse_float(env, input, false, false, native_exception), payload) }
}

struct RationalDecimal {
    start: usize,
    end: usize,
    digits: usize,
    scale: Option<i64>,
}

impl NumericText {
    fn exponent_value(&self, mut offset: usize, negative: bool) -> Option<i64> {
        let mut exponent = 0i64;
        while offset < self.offset {
            let byte = self.byte_at(offset);
            if byte != b'_' {
                let digit = i64::from(byte.wrapping_sub(b'0'));
                let digit = if negative { digit.wrapping_neg() } else { digit };
                exponent = exponent.checked_mul(10)?.checked_add(digit)?;
            }
            offset = offset.wrapping_add(1);
        }
        Some(exponent)
    }

    fn scan_rational_decimal(&mut self) -> Option<RationalDecimal> {
        let start = self.offset;
        let whole = self.scan_digits(10);
        let point = self.current() == b'.';
        let fraction = if point {
            self.offset = self.offset.wrapping_add(1);
            self.scan_digits(10)
        } else {
            0
        };
        if whole == 0 && !point {
            return None;
        }
        let end = self.offset;

        let mut exponent = Some(0i64);
        if (!point || fraction != 0) && matches!(self.current(), b'e' | b'E') {
            let next = self.byte_at(self.offset.wrapping_add(1));
            if next.is_ascii_digit() || matches!(next, b'+' | b'-' | b'/') || numeric_space(next) {
                self.offset = self.offset.wrapping_add(1);
                self.skip_sign();
                let start = self.offset;
                self.scan_digits(10);
                exponent = self.exponent_value(start, next == b'-');
            }
        }

        let scale = exponent.and_then(|exponent| exponent.checked_sub(fraction as i64));
        Some(RationalDecimal { start, end, digits: whole.wrapping_add(fraction), scale })
    }
}

impl RationalDecimal {
    fn coefficient(&self, string: *mut c_void, negative: bool, native_exception: *mut c_void) -> RubyResult<Value> {
        let bytes = unsafe { crate::string_object::string_bytes_address(string) };
        let limit = (i64::MAX as u64 >> 1).wrapping_add(u64::from(negative));
        let mut number = 0u64;
        let mut offset = self.start;
        while offset < self.end {
            let byte = unsafe { bytes.add(offset).read() };
            if byte.is_ascii_digit() {
                let digit = u64::from(byte.wrapping_sub(b'0'));
                let Some(next) = number.checked_mul(10).and_then(|value| value.checked_add(digit)).filter(|&value| value <= limit) else {
                    return box_normalized_integer(string, (self.start, self.end), self.digits, negative, 10, native_exception);
                };
                number = next;
            }
            offset = offset.wrapping_add(1);
        }
        let number = number as i64;
        Ok(Value::from_fixnum(if negative { number.wrapping_neg() } else { number }))
    }
}

fn box_rational_text(
    env: *mut c_void, string: *mut c_void, strict: bool, quiet: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    check_numeric_encoding(env, string, native_exception)?;
    let mut text = NumericText {
        bytes: unsafe { crate::string_object::string_bytes_address(string) },
        length: unsafe { crate::string_object::string_length_at(string) },
        offset: 0,
        separates_digits: false,
    };
    text.skip_space();
    let negative = text.current() == b'-';
    text.skip_sign();
    let numerator = text.scan_rational_decimal();

    let mut denominator = None;
    if numerator.is_some() && text.current() == b'/' {
        let slash = text.offset;
        text.offset = text.offset.wrapping_add(1);
        denominator = text.scan_rational_decimal();
        if denominator.is_none() {
            text.offset = slash;
        }
    }
    if strict {
        text.skip_space();
        if numerator.is_none() || text.offset != text.length {
            return Ok(Value::NIL);
        }
    }

    let mut scale = Some(0);
    let numerator = if let Some(value) = numerator {
        scale = value.scale;
        value.coefficient(string, negative, native_exception)?
    } else {
        Value::from_fixnum(0)
    };
    let denominator = if let Some(value) = denominator {
        scale = scale.zip(value.scale).and_then(|(numerator, denominator)| numerator.checked_sub(denominator));
        value.coefficient(string, false, native_exception)?
    } else {
        Value::from_fixnum(1)
    };

    let scale = match scale {
        Some(scale) => scale,
        None if quiet => return Ok(Value::NIL),
        // Let the Integer backend report an exponent outside its size limit.
        None => i64::MAX,
    };
    if quiet && denominator.as_fixnum() == Some(0) {
        return Ok(Value::NIL);
    }
    scale_rational(env, numerator, denominator, scale, native_exception)
}

/// # Safety
///
/// The environment, receiver and both writable outcome slots must remain live.
#[no_mangle]
unsafe extern "C" fn nat_rust_parse_string_rational(
    env: *mut c_void, string: *mut c_void, strict: bool, quiet: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = box_rational_text(env, string, strict, quiet, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

enum ComplexNumberKind {
    Integer,
    Float,
    Fraction(RationalDecimal),
}

struct ComplexNumber {
    start: usize,
    end: usize,
    negative: bool,
    decimal: RationalDecimal,
    kind: ComplexNumberKind,
}

enum ComplexPart {
    Unit(Value),
    Number(ComplexNumber),
}

enum ComplexForm {
    Real,
    Imaginary,
    Cartesian,
    Polar,
}

fn imaginary_unit(byte: u8) -> bool {
    matches!(byte, b'i' | b'I' | b'j' | b'J')
}

impl NumericText {
    fn scan_complex_unit(&mut self) -> Option<ComplexPart> {
        let sign = self.current();
        let signed = matches!(sign, b'+' | b'-');
        let unit = self.offset.wrapping_add(usize::from(signed));
        if !imaginary_unit(self.byte_at(unit)) {
            return None;
        }
        self.offset = unit.wrapping_add(1);
        Some(ComplexPart::Unit(Value::from_fixnum(if sign == b'-' { -1 } else { 1 })))
    }

    fn scan_complex_number(&mut self, allow_incomplete_exponent_sign: bool) -> Option<ComplexPart> {
        let start = self.offset;
        let negative = self.current() == b'-';
        self.skip_sign();
        let coefficient_start = self.offset;
        let whole = self.scan_digits(10);
        let point = self.current() == b'.' && self.byte_at(self.offset.wrapping_add(1)).is_ascii_digit();
        let fraction = if point {
            self.offset = self.offset.wrapping_add(1);
            self.scan_digits(10)
        } else {
            0
        };
        if whole == 0 && fraction == 0 {
            return None;
        }
        let coefficient_end = self.offset;
        let mut exponent = Some(0i64);
        let mut float = point;
        if matches!(self.current(), b'e' | b'E') {
            let exponent_mark = self.offset;
            self.offset = self.offset.wrapping_add(1);
            let negative_exponent = self.current() == b'-';
            let signed = self.skip_sign();
            let digits_start = self.offset;
            if self.scan_digits(10) != 0 {
                exponent = self.exponent_value(digits_start, negative_exponent);
                float = true;
            } else {
                // A prefix can retain a Float before an incomplete signed exponent,
                // but the incomplete exponent disqualifies a polar angle.
                if signed && !allow_incomplete_exponent_sign {
                    return None;
                }
                float |= signed;
                self.offset = exponent_mark;
            }
        }

        let decimal = RationalDecimal {
            start: coefficient_start,
            end: coefficient_end,
            digits: whole.wrapping_add(fraction),
            scale: exponent.and_then(|value| value.checked_sub(fraction as i64)),
        };
        let kind = if self.current() == b'/' && self.byte_at(self.offset.wrapping_add(1)).is_ascii_digit() {
            self.offset = self.offset.wrapping_add(1);
            let start = self.offset;
            let digits = self.scan_digits(10);
            ComplexNumberKind::Fraction(RationalDecimal { start, end: self.offset, digits, scale: Some(0) })
        } else if float {
            ComplexNumberKind::Float
        } else {
            ComplexNumberKind::Integer
        };
        Some(ComplexPart::Number(ComplexNumber { start, end: self.offset, negative, decimal, kind }))
    }

    fn scan_complex(&mut self) -> Option<(ComplexPart, Option<ComplexPart>, ComplexForm)> {
        self.skip_space();
        if let Some(unit) = self.scan_complex_unit() {
            return Some((unit, None, ComplexForm::Imaginary));
        }
        let first = self.scan_complex_number(true)?;
        let separator = self.current();
        let checkpoint = self.offset;
        let second = match separator {
            b'i' | b'I' | b'j' | b'J' => {
                self.offset = self.offset.wrapping_add(1);
                return Some((first, None, ComplexForm::Imaginary));
            }
            b'@' => {
                self.offset = self.offset.wrapping_add(1);
                if let Some(angle) = self.scan_complex_number(false) {
                    return Some((first, Some(angle), ComplexForm::Polar));
                }
                None
            }
            b'+' | b'-' => {
                if let Some(unit) = self.scan_complex_unit() {
                    return Some((first, Some(unit), ComplexForm::Cartesian));
                }
                let second = self.scan_complex_number(true);
                if second.is_some() && imaginary_unit(self.current()) {
                    self.offset = self.offset.wrapping_add(1);
                    return Some((first, second, ComplexForm::Cartesian));
                }
                second
            }
            _ => None,
        };
        // Keep a scanned second component for numeric errors, then stop at
        // the longest complete expression for prefix conversion.
        self.offset = checkpoint;
        Some((first, second, ComplexForm::Real))
    }
}

impl ComplexPart {
    fn followed_by_double_underscore(&self, text: &NumericText) -> bool {
        match self {
            Self::Number(number) => text.byte_at(number.end) == b'_'
                && text.byte_at(number.end.wrapping_add(1)) == b'_',
            Self::Unit(_) => false,
        }
    }

    fn value(
        self, env: *mut c_void, string: *mut c_void, text: &NumericText, native_exception: *mut c_void,
    ) -> RubyResult<Value> {
        let number = match self {
            Self::Unit(unit) => return Ok(unit),
            Self::Number(number) => number,
        };
        match number.kind {
            ComplexNumberKind::Float => box_float_span(text, (number.start, number.end), native_exception),
            ComplexNumberKind::Integer => number.decimal.coefficient(string, number.negative, native_exception),
            ComplexNumberKind::Fraction(denominator) => {
                let numerator = number.decimal.coefficient(string, number.negative, native_exception)?;
                let denominator = denominator.coefficient(string, false, native_exception)?;
                let scale = number.decimal.scale.unwrap_or(i64::MAX);
                scale_rational(env, numerator, denominator, scale, native_exception)
            }
        }
    }
}

// Keep these tags in sync with string_object.cpp.
enum NumericParseError {
    Invalid,
    Null,
    InvalidFloat,
    FloatNull,
    InvalidInteger,
}

extern "C" {
    fn memchr(bytes: *const c_void, byte: c_int, length: usize) -> *const c_void;
}

fn numeric_parse_error(
    env: *mut c_void, input: Value, error: NumericParseError, raise: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    if !raise {
        return Ok(Value::NIL);
    }
    use crate::errors::Part;
    let parts: &[Part] = match error {
        NumericParseError::Invalid => &[Part::Text(b"invalid value for convert(): "), Part::Inspect(input)],
        NumericParseError::Null => &[Part::Text(b"string contains null byte")],
        NumericParseError::InvalidFloat => &[Part::Text(b"invalid value for Float(): "), Part::Inspect(input)],
        NumericParseError::FloatNull => &[Part::Text(b"string for Float contains null byte")],
        NumericParseError::InvalidInteger => &[Part::Text(b"invalid value for Integer(): "), Part::Inspect(input)],
    };
    crate::errors::raise(env, c"ArgumentError", parts, native_exception)
}

pub(crate) fn parse_rational(
    env: *mut c_void, input: Value, raise: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let result = box_rational_text(env, input.to_bits() as *mut c_void, true, !raise, native_exception)?;
    if result.is_nil() {
        return numeric_parse_error(env, input, NumericParseError::Invalid, raise, native_exception);
    }
    Ok(result)
}

fn zero_polar_argument(value: Value) -> bool {
    value.as_fixnum() == Some(0) || float_operand(value) == Some(0.0)
        || rational_parts(value).is_some_and(|(numerator, _)| numerator.as_fixnum() == Some(0))
}

pub(crate) fn parse_complex(
    env: *mut c_void, input: Value, strict: bool, raise: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let string = input.to_bits() as *mut c_void;
    check_numeric_encoding(env, string, native_exception)?;
    let mut text = NumericText {
        bytes: unsafe { crate::string_object::string_bytes_address(string) },
        length: unsafe { crate::string_object::string_length_at(string) },
        offset: 0,
        separates_digits: false,
    };
    if strict && !unsafe { memchr(text.bytes.cast(), 0, text.length) }.is_null() {
        return numeric_parse_error(env, input, NumericParseError::Null, raise, native_exception);
    }

    let zero = Value::from_fixnum(0);
    let Some((first, second, form)) = text.scan_complex() else {
        return if strict {
            numeric_parse_error(env, input, NumericParseError::Invalid, raise, native_exception)
        } else {
            box_complex(zero, zero, native_exception)
        };
    };
    text.skip_space();
    if strict && first.followed_by_double_underscore(&text) {
        return numeric_parse_error(env, input, NumericParseError::Invalid, raise, native_exception);
    }
    let first = first.value(env, string, &text, native_exception)?;
    text.bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let second = if let Some(second) = second {
        if strict && second.followed_by_double_underscore(&text) {
            return numeric_parse_error(env, input, NumericParseError::Invalid, raise, native_exception);
        }
        second.value(env, string, &text, native_exception)?
    } else {
        zero
    };
    if strict && text.offset != text.length {
        return numeric_parse_error(env, input, NumericParseError::Invalid, raise, native_exception);
    }

    match form {
        ComplexForm::Real => box_complex(first, zero, native_exception),
        ComplexForm::Imaginary | ComplexForm::Cartesian => {
            let (real, imaginary) = if matches!(form, ComplexForm::Imaginary) { (zero, first) } else { (first, second) };
            let imaginary = if rational_parts(imaginary).is_some_and(|(numerator, _)| numerator.as_fixnum() == Some(0)) {
                zero
            } else {
                imaginary
            };
            box_complex(real, imaginary, native_exception)
        }
        ComplexForm::Polar => {
            if zero_polar_argument(first) || zero_polar_argument(second) {
                let imaginary = box_float(0.0, native_exception)?;
                return box_complex(first, imaginary, native_exception);
            }
            let mut detail = 0;
            let status = unsafe { nat_rust_complex_polar(env, first, second, native_exception, &mut detail) };
            read_value_outcome(status, detail)
        }
    }
}

/// # Safety
/// The receiver must be a live String. The environment and writable outcome slots must be valid.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_to_complex(
    env: *mut c_void, receiver: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    unsafe { write_value_outcome(parse_complex(env, receiver, false, false, native_exception), payload) }
}

enum AssignmentTarget {
    Characters { start: i64, width: usize },
    Bytes { start: usize, width: usize },
}

fn string_assignment_target(
    env: *mut c_void, string: *mut c_void, index: Value, count: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<AssignmentTarget> {
    if unsafe { crate::object::is_regexp(index) } {
        let matched = regexp_match(
            env, unsafe { caller_environment(env) }, index, Value::from_bits(string as u64),
            None, MatchOperation::Match, null_mut(), native_exception,
        )?;
        if matched.is_nil() {
            return byte_edit_error(env, ByteEditError::RegexpMiss, 0, native_exception);
        }
        return match lookup_capture_span(env, matched, count, native_exception)? {
            CaptureSpan::Matched(start, width) => Ok(AssignmentTarget::Bytes { start, width }),
            CaptureSpan::OutOfBounds(index) => byte_edit_error(env, ByteEditError::RegexpIndex, index as u64, native_exception),
            CaptureSpan::Unmatched(index) => byte_edit_error(env, ByteEditError::RegexpUnmatched, index as u64, native_exception),
        };
    }

    if count.is_none() {
        if let Some(range) = range_endpoints(index) {
            let size = character_count(string);
            let Some((start, width)) = character_range(env, size, range, native_exception)? else {
                return byte_edit_error(env, ByteEditError::RangeBounds, index.to_bits(), native_exception);
            };
            return Ok(AssignmentTarget::Characters {
                start: start as i64,
                width: width.min(size.wrapping_sub(start)),
            });
        }
        if unsafe { crate::object::is_string(index) } {
            let needle = index.to_bits() as *mut c_void;
            let width = unsafe { crate::string_object::string_length_at(needle) };
            let start = if width == 0 { Some(0) } else { find_literal(env, string, needle, 0, false, native_exception)? };
            let Some(start) = start else { return byte_edit_error(env, ByteEditError::StringMiss, 0, native_exception) };
            return Ok(AssignmentTarget::Bytes { start, width });
        }
    }

    let start = coerce_string_index(env, index, native_exception)?;
    let width = if let Some(count) = count { coerce_string_index(env, count, native_exception)? } else { 1 };
    if width < 0 {
        return byte_edit_error(env, ByteEditError::Length, width as u64, native_exception);
    }
    Ok(AssignmentTarget::Characters { start, width: width as usize })
}

fn assignment_span(
    env: *mut c_void, string: *mut c_void, target: AssignmentTarget, native_exception: *mut c_void,
) -> RubyResult<(usize, usize)> {
    match target {
        AssignmentTarget::Characters { start, width } => {
            let position = if start < 0 { resolve_index(character_count(string), start) } else { Some(start as usize) };
            if let Some(span) = position.and_then(|position| character_slice_span(string, position, width, true)) {
                return Ok(span);
            }
            byte_edit_error(env, ByteEditError::Index, start as u64, native_exception)
        }
        AssignmentTarget::Bytes { start, width } => {
            // Coercion can resize the string after the search, so validate both
            // ends against the live buffer before reusing the byte span.
            let length = unsafe { crate::string_object::string_length_at(string) };
            if length.checked_sub(start).is_some_and(|remaining| width <= remaining) {
                Ok((start, width))
            } else {
                string_modified(env, native_exception)
            }
        }
    }
}

/// # Safety
///
/// The receiver, arguments and environment must stay live across Ruby calls.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_assign_string_slice(
    env: *mut c_void, string: *mut c_void, index: Value, count: Value, has_count: bool, value: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        assert_string_editable(env, string, native_exception)?;
        let target = string_assignment_target(env, string, index, has_count.then_some(count), native_exception)?;
        let replacement = coerce_string(env, value, native_exception)?;
        let target = assignment_span(env, string, target, native_exception)?;
        let width = unsafe { crate::string_object::string_length_at(replacement) };
        splice_string_bytes(env, string, target, replacement, (0, width), native_exception)?;
        Ok(value)
    })();
    unsafe { write_value_outcome(result, payload) }
}

struct ByteSpliceBounds {
    start: i64,
    count: i64,
}

struct ByteSplice {
    env: *mut c_void,
    args: *const c_void,
    native_exception: *mut c_void,
}

fn byte_edit_error<T>(
    env: *mut c_void, kind: ByteEditError, detail: u64, native_exception: *mut c_void,
) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    let ne = native_exception;
    let signed = detail as i64;
    match kind {
        ByteEditError::Arity if detail == 4 => {
            raise(env, c"ArgumentError", &[Part::Text(b"wrong number of arguments (given 4, expected 2, 3, or 5)")], ne)
        }
        ByteEditError::Arity => {
            let parts = [Part::Text(b"wrong number of arguments (given "), Part::Integer(signed), Part::Text(b", expected 2..5)")];
            raise(env, c"ArgumentError", &parts, ne)
        }
        ByteEditError::RangeType => {
            let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(Value::from_bits(detail)), Part::Text(b" (expected Range)")];
            raise(env, c"TypeError", &parts, ne)
        }
        ByteEditError::RangeBounds => raise(env, c"RangeError", &[Part::Inspect(Value::from_bits(detail)), Part::Text(b" out of range")], ne),
        ByteEditError::Index => raise(env, c"IndexError", &[Part::Text(b"index "), Part::Integer(signed), Part::Text(b" out of string")], ne),
        ByteEditError::Length => raise(env, c"IndexError", &[Part::Text(b"negative length "), Part::Integer(signed)], ne),
        ByteEditError::Boundary => {
            let parts = [Part::Text(b"offset "), Part::Integer(signed), Part::Text(b" does not land on character boundary")];
            raise(env, c"IndexError", &parts, ne)
        }
        ByteEditError::RegexpMiss => raise(env, c"IndexError", &[Part::Text(b"regexp not matched")], ne),
        ByteEditError::RegexpIndex => {
            raise(env, c"IndexError", &[Part::Text(b"index "), Part::Integer(signed), Part::Text(b" out of regexp")], ne)
        }
        ByteEditError::RegexpUnmatched => {
            raise(env, c"IndexError", &[Part::Text(b"regexp group "), Part::Integer(signed), Part::Text(b" not matched")], ne)
        }
        ByteEditError::StringMiss => raise(env, c"IndexError", &[Part::Text(b"string not matched")], ne),
    }
}

impl ByteSplice {
    fn argument(&self, index: usize) -> Value {
        unsafe { nat_rust_argument_value(self.args, index) }
    }

    fn integer(&self, index: usize) -> RubyResult<i64> {
        coerce_string_index(self.env, self.argument(index), self.native_exception)
    }

    fn error<T>(&self, kind: ByteEditError, detail: u64) -> RubyResult<T> {
        byte_edit_error(self.env, kind, detail, self.native_exception)
    }

    fn replacement(&self, index: usize) -> RubyResult<*mut c_void> {
        coerce_string(self.env, self.argument(index), self.native_exception)
    }

    fn range(&self, string: *mut c_void, operand: Value) -> RubyResult<ByteSpliceBounds> {
        let mut range = ByteSliceRange { begin: Value::NIL, end: Value::NIL, exclude_end: false };
        if !unsafe { nat_rust_string_byteslice_range(operand, &mut range) } {
            return self.error(ByteEditError::RangeType, operand.to_bits());
        }
        let size = unsafe { crate::string_object::string_length_at(string) };
        let begin = if range.begin.is_nil() { 0 } else { coerce_string_index(self.env, range.begin, self.native_exception)? };
        let end = if range.end.is_nil() { -1 } else { coerce_string_index(self.env, range.end, self.native_exception)? };
        let Some(start) = slice_start(size, begin, true) else {
            return self.error(ByteEditError::RangeBounds, operand.to_bits());
        };
        let width = range_width(size, start as i64, end, range.end.is_nil() || !range.exclude_end);
        Ok(ByteSpliceBounds { start: start as i64, count: width.min(size.wrapping_sub(start) as i64) })
    }

    fn span(&self, string: *mut c_void, bounds: ByteSpliceBounds) -> RubyResult<(usize, usize)> {
        let size = unsafe { crate::string_object::string_length_at(string) };
        let Some(start) = slice_start(size, bounds.start, true) else {
            return self.error(ByteEditError::Index, bounds.start as u64);
        };
        if bounds.count < 0 {
            return self.error(ByteEditError::Length, bounds.count as u64);
        }
        let count = (bounds.count as usize).min(size.wrapping_sub(start));
        let end = start.wrapping_add(count);
        if !unsafe { nat_rust_bytesplice_boundary(string, start) } {
            return self.error(ByteEditError::Boundary, start as u64);
        }
        if !unsafe { nat_rust_bytesplice_boundary(string, end) } {
            return self.error(ByteEditError::Boundary, end as u64);
        }
        Ok((start, count))
    }

    fn splice(&self, string: *mut c_void, argc: usize) -> RubyResult<Value> {
        if !matches!(argc, 2 | 3 | 5) {
            return self.error(ByteEditError::Arity, argc as u64);
        }
        let mut detail = 0;
        let status = unsafe {
            nat_rust_prepare_string_trim(self.env, string, false, true, self.native_exception, &mut detail)
        };
        read_outcome(status, detail)?;

        let first = self.argument(0);
        let numeric = argc == 5 || (argc == 3 && (first.as_fixnum().is_some() || unsafe { crate::object::is_integer(first) }));
        let (target, replacement, source) = if numeric {
            let target = ByteSpliceBounds { start: self.integer(0)?, count: self.integer(1)? };
            let replacement = self.replacement(2)?;
            let source = if argc == 5 {
                Some(ByteSpliceBounds { start: self.integer(3)?, count: self.integer(4)? })
            } else {
                None
            };
            (target, replacement, source)
        } else {
            let target = self.range(string, first)?;
            let replacement = self.replacement(1)?;
            let source = if argc == 3 { Some(self.range(replacement, self.argument(2))?) } else { None };
            (target, replacement, source)
        };

        let (start, count) = self.span(string, target)?;
        let (source_start, source_count) = if let Some(source) = source {
            self.span(replacement, source)?
        } else {
            (0, unsafe { crate::string_object::string_length_at(replacement) })
        };
        splice_string_bytes(self.env, string, (start, count), replacement, (source_start, source_count), self.native_exception)
    }
}

/// # Safety
///
/// The native caller keeps the argument frame and receiver live through callbacks.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_bytesplice(
    env: *mut c_void, string: *mut c_void, args: *const c_void, argc: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let operation = ByteSplice { env, args, native_exception };
    unsafe { write_value_outcome(operation.splice(string, argc), payload) }
}

extern "C" {
}

fn coerce_string_byte(env: *mut c_void, argument: Value, native_exception: *mut c_void) -> RubyResult<u8> {
    if let Some(integer) = argument.as_fixnum() {
        return Ok(integer as u8);
    }
    let mut detail = 0;
    let status = unsafe { nat_rust_coerce_string_byte(env, argument, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? as u8)
}

/// # Safety
///
/// The caller keeps the receiver, argument, and environment live.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_getbyte(
    env: *mut c_void, string: *mut c_void, index: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let index = coerce_string_index(env, index, native_exception)?;
        let size = unsafe { crate::string_object::string_length_at(string) };
        let Some(offset) = resolve_index(size, index) else { return Ok(Value::NIL) };
        let byte = unsafe { nat_rust_string_byte_at(string, offset) };
        Ok(if byte < 0 { Value::NIL } else { Value::from_fixnum(i64::from(byte)) })
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the operands live and applies a successful edit without
/// further Ruby callbacks.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_setbyte(
    env: *mut c_void, string: *mut c_void, index: Value, argument: Value, offset: *mut usize,
    byte: *mut u8, apply: *mut bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let index = coerce_string_index(env, index, native_exception)?;
        let size = unsafe { crate::string_object::string_length_at(string) };
        let Some(index_in_bytes) = resolve_index(size, index) else {
            return byte_edit_error(env, ByteEditError::Index, index as u64, native_exception);
        };
        let value = coerce_string_byte(env, argument, native_exception)?;
        let mut detail = 0;
        let status = unsafe {
            nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        // Coercion can resize the receiver. Keep the resolved offset and
        // leave the string alone if its new contents no longer contain it.
        unsafe {
            offset.write(index_in_bytes);
            byte.write(value);
            apply.write(index_in_bytes < crate::string_object::string_length_at(string));
        }
        Ok(argument)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Keep these tags in sync with string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum StringAlignment {
    Left,
    Center,
    Right,
}

enum StringBuildError {
    NegativeRepeat,
    TooLarge,
    EmptyPadding,
}

extern "C" {
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn memset(destination: *mut c_void, value: c_int, length: usize) -> *mut c_void;
}

const MAX_STRING_BYTES: usize = (isize::MAX as usize) - 1; // Includes room for the terminator.

fn string_build_error<T>(
    env: *mut c_void, error: StringBuildError, native_exception: *mut c_void,
) -> RubyResult<T> {
    let message: &[u8] = match error {
        StringBuildError::NegativeRepeat => b"negative argument",
        StringBuildError::TooLarge => b"argument too big",
        StringBuildError::EmptyPadding => b"zero width padding",
    };
    crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(message)], native_exception)
}

pub(crate) fn allocate_sized_string(
    size: usize, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<(Value, *mut u8)> {
    let mut bytes = null_mut();
    let mut detail = 0;
    let status = unsafe { nat_rust_allocate_sized_string(size, encoding, &mut bytes, native_exception, &mut detail) };
    Ok((read_value_outcome(status, detail)?, bytes))
}

pub(crate) fn copy_string_span(
    string: *mut c_void, start: usize, length: usize, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let encoding = unsafe { crate::string_object::string_encoding(string) };
    copy_encoded_span(string, encoding, start, length, native_exception)
}

fn copy_encoded_span(
    string: *mut c_void, encoding: *mut c_void, start: usize, length: usize, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (result, bytes) = allocate_sized_string(length, encoding, native_exception)?;
    if length != 0 {
        // Read the buffer after allocation, which can run the collector.
        unsafe { memcpy(bytes.cast(), crate::string_object::string_bytes_address(string).add(start).cast(), length) };
    }
    Ok(result)
}

fn compatible_string_encoding(
    env: *mut c_void, left: *mut c_void, right: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    let mut detail = 0;
    let status = unsafe { nat_rust_compatible_string_encoding(env, left, right, native_exception, &mut detail) };
    Ok(read_outcome(status, detail)? as *mut c_void)
}

// The input and output buffers are distinct. The destination has room for
// full repeats followed by an optional prefix of the same byte pattern.
unsafe fn write_pattern(output: *mut u8, pattern: *const u8, pattern_len: usize, total: usize) {
    if total == 0 {
        return;
    }
    let mut written = pattern_len.min(total);
    unsafe { memcpy(output.cast(), pattern.cast(), written) };
    while written < total {
        let count = written.min(total.wrapping_sub(written));
        unsafe { memcpy(output.add(written).cast(), output.cast(), count) };
        written = written.wrapping_add(count);
    }
}

/// # Safety
///
/// The native caller keeps the string and argument live across conversion and allocation.
#[no_mangle]
unsafe extern "C" fn nat_rust_repeat_string(
    env: *mut c_void, string: *mut c_void, count: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let count = coerce_string_index(env, count, native_exception)?;
        if count < 0 {
            return string_build_error(env, StringBuildError::NegativeRepeat, native_exception);
        }
        let length = unsafe { crate::string_object::string_length_at(string) };
        let Some(size) = length.checked_mul(count as usize).filter(|&size| size <= MAX_STRING_BYTES) else {
            return string_build_error(env, StringBuildError::TooLarge, native_exception);
        };
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        let (result, bytes) = allocate_sized_string(size, encoding, native_exception)?;
        if size != 0 {
            unsafe { write_pattern(bytes, crate::string_object::string_bytes_address(string), length, size) };
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

/// # Safety
///
/// The caller keeps the string live across allocation and supplies writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_first_string_character(
    string: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let mut end = 0;
    unsafe { string_next_character(string, &mut end) };
    let outcome = copy_string_span(string, 0, end, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller supplies a live environment and string and writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_ord(
    env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut offset = 0;
        let mut detail = 0;
        let status = unsafe { nat_rust_string_trim_codepoint(env, string, &mut offset, false, native_exception, &mut detail) };
        let codepoint = read_outcome(status, detail)?;
        if codepoint == u64::MAX {
            return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"empty string")], native_exception);
        }
        Ok(Value::from_nonnegative_fixnum(codepoint as usize))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Both callers allocate a distinct output buffer with room for the entire
// string. Decode forward so malformed sequences are split as in String#chars.
unsafe extern "C" fn write_reversed_string(context: *const c_void, output: *mut u8) {
    let string = context.cast_mut();
    let length = unsafe { crate::string_object::string_length_at(string) };
    let input = unsafe { crate::string_object::string_bytes_address(string) };
    let mut end = 0;
    while end < length {
        let start = end;
        if !unsafe { string_next_character(string, &mut end) } || end <= start || end > length {
            unsafe { abort() };
        }
        unsafe {
            memcpy(output.add(length.wrapping_sub(end)).cast(), input.add(start).cast(), end.wrapping_sub(start));
        }
    }
}

/// # Safety
///
/// The native caller keeps the string and environment live across allocation
/// and supplies writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_reverse_string(
    env: *mut c_void, string: *mut c_void, inplace: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        if inplace {
            let status = unsafe { nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        let length = unsafe { crate::string_object::string_length_at(string) };
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        if inplace {
            if length <= 1 {
                return Ok(Value::from_bits(string as u64));
            }
            let status = unsafe {
                nat_rust_write_string_buffer(string, encoding, length, 0, string, write_reversed_string, native_exception, &mut detail)
            };
            return read_value_outcome(status, detail);
        }
        let (result, output) = allocate_sized_string(length, encoding, native_exception)?;
        unsafe { write_reversed_string(string, output) };
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn padding_bytes(pad: *mut c_void, chars: usize, pattern_chars: usize, pattern_len: usize) -> Option<usize> {
    let repeats = chars.checked_div(pattern_chars)?;
    let partial_chars = chars.wrapping_sub(repeats.wrapping_mul(pattern_chars));
    let mut bytes = 0;
    let mut remaining = partial_chars;
    while remaining > 0 && unsafe { string_next_character(pad, &mut bytes) } {
        remaining = remaining.wrapping_sub(1);
    }
    repeats.checked_mul(pattern_len)?.checked_add(bytes)
}

/// # Safety
///
/// The native caller keeps the operands and environment live across callbacks.
#[no_mangle]
unsafe extern "C" fn nat_rust_pad_string(
    env: *mut c_void, string: *mut c_void, width: Value, padding: Value, supplied: bool,
    alignment: StringAlignment, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let width = coerce_string_index(env, width, native_exception)?.max(0) as usize;
        let mut encoding = unsafe { crate::string_object::string_encoding(string) };
        let mut pad = null_mut();
        let mut pad_len = 1;
        if supplied {
            pad = coerce_string(env, padding, native_exception)?;
            pad_len = unsafe { crate::string_object::string_length_at(pad) };
            if pad_len == 0 {
                return string_build_error(env, StringBuildError::EmptyPadding, native_exception);
            }
            encoding = compatible_string_encoding(env, string, pad, native_exception)?;
        }
        let needed = width.saturating_sub(character_count(string));
        let length = unsafe { crate::string_object::string_length_at(string) };
        if needed == 0 {
            return copy_string_span(string, 0, length, native_exception);
        }
        let left = match alignment {
            StringAlignment::Left => 0,
            StringAlignment::Center => needed >> 1,
            StringAlignment::Right => needed,
        };
        let right = needed.wrapping_sub(left);
        let sizes = if pad.is_null() {
            Some((left, right))
        } else {
            let chars = character_count(pad);
            if chars == 0 {
                return string_build_error(env, StringBuildError::EmptyPadding, native_exception);
            }
            padding_bytes(pad, left, chars, pad_len).zip(padding_bytes(pad, right, chars, pad_len))
        };
        let Some((left, right)) = sizes else {
            return string_build_error(env, StringBuildError::TooLarge, native_exception);
        };
        let Some(size) = left.checked_add(length).and_then(|size| size.checked_add(right)).filter(|&size| size <= MAX_STRING_BYTES) else {
            return string_build_error(env, StringBuildError::TooLarge, native_exception);
        };
        let (result, bytes) = allocate_sized_string(size, encoding, native_exception)?;
        let pattern = if pad.is_null() { b" ".as_ptr() } else { unsafe { crate::string_object::string_bytes_address(pad) } };
        unsafe {
            write_pattern(bytes, pattern, pad_len, left);
            if length != 0 {
                memcpy(bytes.add(left).cast(), crate::string_object::string_bytes_address(string).cast(), length);
            }
            write_pattern(bytes.add(left.wrapping_add(length)), pattern, pad_len, right);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The native caller keeps its interpolation buffer, operand, and frame alive
/// across Ruby calls and supplies writable outcome slots.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_interpolate_string(
    env: *mut c_void, receiver: *mut c_void, part: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut fragment = part;
        if !unsafe { crate::object::is_string(fragment) } {
            let mut detail = 0;
            let status = unsafe { interpolation_to_s(env, part, native_exception, &mut detail) };
            fragment = read_value_outcome(status, detail)?;
            if !unsafe { crate::object::is_string(fragment) } {
                fragment = crate::kernel_module::default_inspect(env, part, native_exception)?;
            }
        }
        append_string(env, receiver, fragment.to_bits() as *mut c_void, native_exception)?;
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

pub(crate) fn joined_string_size(
    env: *mut c_void, left: usize, right: usize, native_exception: *mut c_void,
) -> RubyResult<usize> {
    if let Some(size) = left.checked_add(right).filter(|&size| size <= MAX_STRING_BYTES) {
        Ok(size)
    } else {
        string_build_error(env, StringBuildError::TooLarge, native_exception)
    }
}

fn concat_operand(
    env: *mut c_void, receiver: *mut c_void, argument: Value, allow_codepoint: bool,
    native_exception: *mut c_void,
) -> RubyResult<*mut c_void> {
    if allow_codepoint && (argument.as_fixnum().is_some() || unsafe { crate::object::is_integer(argument) }) {
        let encoding = unsafe { crate::string_object::string_encoding(receiver) };
        let character = crate::integer_methods::chr_for_concat(env, argument, encoding, native_exception)?;
        Ok(character.to_bits() as *mut c_void)
    } else {
        coerce_string(env, argument, native_exception)
    }
}

fn append_string(
    env: *mut c_void, receiver: *mut c_void, operand: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<()> {
    let length = unsafe { crate::string_object::string_length_at(operand) };
    if length == 0 {
        return Ok(());
    }
    joined_string_size(env, unsafe { crate::string_object::string_length_at(receiver) }, length, native_exception)?;
    let encoding = compatible_string_encoding(env, receiver, operand, native_exception)?;
    append_string_with_encoding(receiver, operand, encoding, native_exception)
}

fn append_string_with_encoding(
    receiver: *mut c_void, operand: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe {
        nat_rust_append_compatible_string(receiver, operand, encoding, native_exception, &mut detail)
    };
    read_outcome(status, detail).map(|_| ())
}

// Keep these tags and option bits in sync with string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum StringCase {
    Upper,
    Lower,
    Title,
    Swap,
}

enum CaseOptionError {
    Invalid,
    InvalidSecond,
    TooMany,
    Fold,
}

const CASE_ASCII: u8 = 1;
const CASE_TURKIC: u8 = 2;
const CASE_LITHUANIAN: u8 = 4;
const CASE_FOLD: u8 = 8;


fn case_options(operation: StringCase, first: Value, second: Value, count: u8) -> Result<u8, CaseOptionError> {
    if count == 0 {
        return Ok(0);
    }
    let first = unsafe { nat_rust_string_case_option(first) };
    if count == 2 {
        let other_locale = match first {
            CASE_TURKIC => CASE_LITHUANIAN,
            CASE_LITHUANIAN => CASE_TURKIC,
            _ => return Err(CaseOptionError::TooMany),
        };
        if unsafe { nat_rust_string_case_option(second) } != other_locale {
            return Err(CaseOptionError::InvalidSecond);
        }
        return Ok(first | other_locale);
    }
    if first == 0 {
        return Err(CaseOptionError::Invalid);
    }
    if first == CASE_FOLD && !matches!(operation, StringCase::Lower) {
        return Err(CaseOptionError::Fold);
    }
    Ok(first)
}

// Keep these tags in sync with string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum StringComparison {
    Order,
    Equal,
    AsciiCase,
    FoldCase,
}

extern "C" {
}

pub(crate) fn byte_order(left: *const u8, left_len: usize, right: *const u8, right_len: usize) -> Ordering {
    let length = left_len.min(right_len);
    if length != 0 {
        let difference = unsafe { memcmp(left.cast(), right.cast(), length) };
        if difference != 0 {
            return difference.cmp(&0);
        }
    }
    left_len.cmp(&right_len)
}

fn string_byte_order(left: *mut c_void, right: *mut c_void) -> Ordering {
    unsafe {
        byte_order(crate::string_object::string_bytes_address(left), crate::string_object::string_length_at(left),
            crate::string_object::string_bytes_address(right), crate::string_object::string_length_at(right))
    }
}

pub(crate) fn ordering_value(order: Ordering) -> Value {
    match order {
        Ordering::Less => Value::NEGATIVE_ONE,
        Ordering::Equal => Value::from_fixnum(0),
        Ordering::Greater => Value::from_fixnum(1),
    }
}

fn ordered_strings(left: *mut c_void, right: *mut c_void) -> Value {
    let bytes = string_byte_order(left, right);
    if bytes == Ordering::Equal && !unsafe { nat_rust_strings_are_compatible(left, right) } {
        let left = unsafe { crate::string_object::string_encoding_index(left) };
        let right = unsafe { crate::string_object::string_encoding_index(right) };
        return ordering_value(left.cmp(&right));
    }
    ordering_value(bytes)
}

/// # Safety
///
/// The caller keeps the string and argument alive for the duration of the call.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_string_eql(left: *mut c_void, right: Value) -> bool {
    if !unsafe { crate::object::is_string(right) } {
        return false;
    }
    let right = right.to_bits() as *mut c_void;
    string_byte_order(left, right) == Ordering::Equal && unsafe { nat_rust_strings_are_compatible(left, right) }
}

struct CaseCharacter {
    bytes: *const u8,
    width: usize,
    ascii: Option<u8>,
}

struct AsciiCaseChars {
    string: *mut c_void,
    bytes: *const u8,
    length: usize,
    offset: usize,
    bytewise: bool,
}

impl AsciiCaseChars {
    fn new(string: *mut c_void) -> Self {
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        Self {
            string,
            bytes: unsafe { crate::string_object::string_bytes_address(string) },
            length: unsafe { crate::string_object::string_length_at(string) },
            offset: 0,
            bytewise: unsafe { nat_rust_string_case_is_byte_encoding(encoding, true) },
        }
    }

    fn next(&mut self) -> Option<CaseCharacter> {
        if self.offset >= self.length {
            return None;
        }
        let start = self.offset;
        let bytes = unsafe { self.bytes.add(start) };
        let ascii = if self.bytewise {
            self.offset = start.wrapping_add(1);
            let byte = unsafe { bytes.read() };
            byte.is_ascii().then_some(byte)
        } else {
            let decoded = unsafe { nat_rust_regexp_quote_character(self.string, &mut self.offset) };
            self.offset = self.offset.max(start.wrapping_add(1)).min(self.length);
            (decoded >= 0).then_some(decoded as u8)
        };
        Some(CaseCharacter { bytes, width: self.offset.wrapping_sub(start), ascii })
    }
}

fn ascii_case_order(left: *mut c_void, right: *mut c_void) -> Value {
    let mut left = AsciiCaseChars::new(left);
    let mut right = AsciiCaseChars::new(right);
    loop {
        let order = match (left.next(), right.next()) {
            (Some(a), Some(b)) => match (a.ascii, b.ascii) {
                (Some(a), Some(b)) => a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()),
                _ => byte_order(a.bytes, a.width, b.bytes, b.width),
            },
            (Some(_), None) => return ordering_value(Ordering::Greater),
            (None, Some(_)) => return ordering_value(Ordering::Less),
            (None, None) => return ordering_value(Ordering::Equal),
        };
        if order != Ordering::Equal {
            return ordering_value(order);
        }
    }
}

fn reverse_string_comparison(
    env: *mut c_void, left: Value, right: Value, order: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_check_string_comparison_method(env, right, order, native_exception, &mut detail) };
    if !read_value_outcome(status, detail)?.is_truthy() {
        return Ok(if order { Value::NIL } else { Value::from_bool(false) });
    }
    let result = compare_elements(env, native_exception, right, left, if order { Comparison::Order } else { Comparison::Equal })?;
    if !order {
        return Ok(Value::from_bool(result.is_truthy()));
    }
    if result.is_nil() {
        return Ok(result);
    }
    let sign = crate::comparison_sign(env, result, native_exception)?;
    Ok(ordering_value(0.cmp(&sign)))
}

/// # Safety
///
/// The environment and arguments must stay live across Ruby calls. The
/// recursion slot belongs to the current fiber and both outcomes are writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_compare_strings(
    env: *mut c_void, left: *mut c_void, other: Value, operation: StringComparison, slot: *mut *const RecursionFrame,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let left_value = Value::from_bits(left as u64);
        let order = matches!(operation, StringComparison::Order);
        let equality = matches!(operation, StringComparison::Equal);
        let direct_string = unsafe { crate::object::is_string(other) };
        if equality && direct_string {
            return Ok(Value::from_bool(unsafe { nat_rust_string_eql(left, other) }));
        }
        if (order || equality) && !direct_string {
            return unsafe {
                with_comparison(slot, left, other.to_bits() as *mut c_void, if order { Comparison::Order } else { Comparison::Equal },
                    |recursive| {
                        if recursive {
                            return Ok(if order { Value::NIL } else { Value::from_bool(false) });
                        }
                        if order {
                            let converted = try_convert_string(env, other, native_exception)?;
                            if !converted.is_nil() {
                                return Ok(ordered_strings(left, converted.to_bits() as *mut c_void));
                            }
                        }
                        reverse_string_comparison(env, left_value, other, order, native_exception)
                    })
            };
        }
        let right = if direct_string {
            other
        } else {
            try_convert_string(env, other, native_exception)?
        };
        if right.is_nil() {
            return Ok(Value::NIL);
        }
        let right = right.to_bits() as *mut c_void;
        if order {
            return Ok(ordered_strings(left, right));
        }
        if !unsafe { nat_rust_strings_are_compatible(left, right) } {
            return Ok(Value::NIL);
        }
        if matches!(operation, StringComparison::AsciiCase) {
            return Ok(ascii_case_order(left, right));
        }
        if unsafe { crate::string_object::string_length_at(left) == 0 && crate::string_object::string_length_at(right) == 0 } {
            return Ok(Value::from_bool(true));
        }
        let left = convert_string_case(env, left, StringCase::Lower, CASE_FOLD, false, native_exception)?;
        let right = convert_string_case(env, right, StringCase::Lower, CASE_FOLD, false, native_exception)?;
        let equal = string_byte_order(left.to_bits() as *mut c_void, right.to_bits() as *mut c_void) == Ordering::Equal;
        Ok(Value::from_bool(equal))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn map_ascii_case(byte: u8, operation: StringCase) -> u8 {
    match operation {
        StringCase::Upper | StringCase::Title => byte.to_ascii_uppercase(),
        StringCase::Lower => byte.to_ascii_lowercase(),
        StringCase::Swap if byte.is_ascii_lowercase() => byte.to_ascii_uppercase(),
        StringCase::Swap => byte.to_ascii_lowercase(),
    }
}

/// # Safety
///
/// The caller keeps the receiver and environment live across allocations and
/// any warnings, and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_convert_string_case(
    env: *mut c_void, string: *mut c_void, first: Value, second: Value, count: u8, operation: StringCase,
    inplace: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let flags = match case_options(operation, first, second, count) {
            Ok(flags) => flags,
            Err(error) => {
                let message: &[u8] = match error {
                    CaseOptionError::Invalid => b"invalid option",
                    CaseOptionError::InvalidSecond => b"invalid second option",
                    CaseOptionError::TooMany => b"too many options",
                    CaseOptionError::Fold => b"option :fold only allowed for downcasing",
                };
                return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(message)], native_exception);
            }
        };
        convert_string_case(env, string, operation, flags, inplace, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn convert_string_case(
    env: *mut c_void, string: *mut c_void, operation: StringCase, flags: u8, inplace: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut detail = 0;
    if inplace {
        let status = unsafe { nat_rust_prepare_string_trim(env, string, false, true, native_exception, &mut detail) };
        read_outcome(status, detail)?;
    }
    let status = unsafe { nat_rust_prepare_string_trim(env, string, true, false, native_exception, &mut detail) };
    read_outcome(status, detail)?;
    let length = unsafe { crate::string_object::string_length_at(string) };
    let encoding = unsafe { crate::string_object::string_encoding(string) };
    let simple = matches!(operation, StringCase::Upper | StringCase::Lower);
    let bytewise = (flags == 0 && unsafe { nat_rust_string_case_is_byte_encoding(encoding, false) })
        || (flags == CASE_ASCII && simple && unsafe { nat_rust_string_case_is_byte_encoding(encoding, true) });
    let mut position = 0;
    let mut run_start = 0;
    let mut output = Value::NIL;
    let mut mapped = [0u8; 32];
    while position < length {
        let start = position;
        let operation = if start != 0 && matches!(operation, StringCase::Title) { StringCase::Lower } else { operation };
        let mapped_len = if bytewise {
            let byte = unsafe { crate::string_object::string_bytes_address(string).add(start).read() };
            mapped[0] = map_ascii_case(byte, operation);
            position = position.wrapping_add(1);
            1
        } else {
            let status = unsafe {
                nat_rust_map_string_case_character(env, string, &mut position, operation, flags,
                    mapped.as_mut_ptr(), mapped.len(), native_exception, &mut detail)
            };
            read_outcome(status, detail)? as usize
        };
        if mapped_len == position.wrapping_sub(start) && unsafe {
            memcmp(crate::string_object::string_bytes_address(string).add(start).cast(), mapped.as_ptr().cast(), mapped_len) == 0
        } {
            continue;
        }
        if output.is_nil() {
            output = allocate_sized_string(0, encoding, native_exception)?.0;
        }
        let destination = output.to_bits() as *mut c_void;
        append_string_span(env, destination, string, run_start, start.wrapping_sub(run_start), native_exception)?;
        joined_string_size(env, unsafe { crate::string_object::string_length_at(destination) }, mapped_len, native_exception)?;
        let status = unsafe {
            nat_rust_append_string_bytes(destination, mapped.as_ptr(), mapped_len, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        run_start = position;
    }
    if output.is_nil() {
        return if inplace { Ok(Value::NIL) } else { copy_string_span(string, 0, length, native_exception) };
    }
    let destination = output.to_bits() as *mut c_void;
    append_string_span(env, destination, string, run_start, length.wrapping_sub(run_start), native_exception)?;
    if inplace {
        let status = unsafe { nat_rust_replace_string_contents(env, string, destination, native_exception, &mut detail) };
        return read_value_outcome(status, detail);
    }
    Ok(output)
}

// Keep these tags in sync with string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum SelectorOperation {
    Count,
    Delete,
    Squeeze,
}

extern "C" {
    fn realloc(pointer: *mut c_void, bytes: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

struct SelectorReader {
    env: *mut c_void,
    string: *mut c_void,
    offset: usize,
    native_exception: *mut c_void,
}

impl SelectorReader {
    fn next(&mut self) -> RubyResult<Option<u64>> {
        let mut detail = 0;
        let status = unsafe {
            nat_rust_next_selector_codepoint(self.env, self.string, &mut self.offset, self.native_exception, &mut detail)
        };
        let codepoint = read_outcome(status, detail)?;
        Ok((codepoint != u64::MAX).then_some(codepoint))
    }

    fn next_escaped(&mut self) -> RubyResult<Option<u64>> {
        let first = self.next()?;
        if first == Some(u64::from(b'\\')) {
            return Ok(self.next()?.or(first));
        }
        Ok(first)
    }
    fn consume_negation(&mut self) -> RubyResult<bool> {
        let length = unsafe { crate::string_object::string_length_at(self.string) };
        let negated = self.next()? == Some(u64::from(b'^')) && self.offset < length;
        if !negated {
            self.offset = 0;
        }
        Ok(negated)
    }

    fn next_range(&mut self) -> RubyResult<Option<(u64, u64)>> {
        let Some(first) = self.next_escaped()? else { return Ok(None) };
        let after_first = self.offset;
        let last = if self.next()? == Some(u64::from(b'-')) {
            self.next_escaped()?
        } else {
            None
        };
        let last = match last {
            Some(last) if first > last => {
                let mut detail = 0;
                let status = unsafe {
                    nat_rust_invalid_selector_range(self.env, self.string, first, last, self.native_exception, &mut detail)
                };
                read_outcome(status, detail)?;
                unsafe { abort() };
            }
            Some(last) => last,
            None => {
                self.offset = after_first;
                first
            }
        };
        Ok(Some((first, last)))
    }
}

struct CodepointRanges {
    entries: *mut (u64, u64),
    len: usize,
    capacity: usize,
}

impl CodepointRanges {
    fn new() -> Self {
        Self { entries: null_mut(), len: 0, capacity: 0 }
    }

    fn push(&mut self, first: u64, last: u64) {
        if self.len == self.capacity {
            let capacity = self.capacity.saturating_mul(2).max(4);
            let Some(bytes) = capacity.checked_mul(core::mem::size_of::<(u64, u64)>()) else {
                unsafe { abort() };
            };
            let ranges: *mut (u64, u64) = unsafe { realloc(self.entries.cast(), bytes) }.cast();
            if ranges.is_null() {
                unsafe { abort() };
            }
            self.entries = ranges;
            self.capacity = capacity;
        }
        unsafe { self.entries.add(self.len).write((first, last)) };
        self.len = self.len.wrapping_add(1);
    }

    fn iter(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let mut index = 0;
        core::iter::from_fn(move || {
            if index == self.len {
                return None;
            }
            let range = unsafe { self.entries.add(index).read() };
            index = index.wrapping_add(1);
            Some(range)
        })
    }
}

impl Drop for CodepointRanges {
    fn drop(&mut self) {
        unsafe { free(self.entries.cast()) };
    }
}

struct SelectorSet {
    ranges: CodepointRanges,
    byte_members: [bool; 256],
    negated: bool,
    next: *mut Self,
}

impl SelectorSet {
    fn parse(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void) -> RubyResult<Self> {
        let mut reader = SelectorReader { env, string, offset: 0, native_exception };
        let mut set = Self {
            ranges: CodepointRanges::new(),
            byte_members: [false; 256],
            negated: reader.consume_negation()?,
            next: null_mut(),
        };
        while let Some((first, last)) = reader.next_range()? {
            set.insert(first, last);
        }
        Ok(set)
    }

    fn insert(&mut self, first: u64, last: u64) {
        let mut codepoint = first;
        while codepoint <= last.min(255) {
            unsafe { self.byte_members.as_mut_ptr().add(codepoint as usize).write(true) };
            codepoint = codepoint.wrapping_add(1);
        }
        if last >= 256 {
            self.ranges.push(first, last);
        }
    }

    fn contains(&self, codepoint: u64) -> bool {
        let found = if codepoint < 256 {
            unsafe { self.byte_members.as_ptr().add(codepoint as usize).read() }
        } else {
            self.ranges.iter().any(|(first, last)| first <= codepoint && codepoint <= last)
        };
        found != self.negated
    }
}

struct SelectorIntersection(*mut SelectorSet);

impl SelectorIntersection {
    fn contains(&self, codepoint: u64) -> bool {
        let mut set = self.0;
        while let Some(selector) = unsafe { set.as_ref() } {
            if !selector.contains(codepoint) {
                return false;
            }
            set = selector.next;
        }
        true
    }
}

impl Drop for SelectorIntersection {
    fn drop(&mut self) {
        while let Some(set) = unsafe { self.0.as_ref() } {
            let current = self.0;
            self.0 = set.next;
            unsafe {
                core::ptr::drop_in_place(current);
                free(current.cast());
            }
        }
    }
}

extern "C" {
}

struct TranslationAlphabet {
    ranges: CodepointRanges,
    length: u64,
    last: Option<u64>,
}

impl TranslationAlphabet {
    fn read(reader: &mut SelectorReader, limit: u64) -> RubyResult<Self> {
        let mut alphabet = Self { ranges: CodepointRanges::new(), length: 0, last: None };
        while alphabet.length < limit {
            let Some((first, last)) = reader.next_range()? else { break };
            alphabet.ranges.push(first, last);
            alphabet.length = alphabet.length.saturating_add(last.wrapping_sub(first).wrapping_add(1));
            alphabet.last = Some(last);
        }
        Ok(alphabet)
    }

    fn position(&self, codepoint: u64) -> Option<u64> {
        let mut position = None;
        let mut offset = 0u64;
        for (first, last) in self.ranges.iter() {
            if first <= codepoint && codepoint <= last {
                position = Some(offset.saturating_add(codepoint.wrapping_sub(first)));
            }
            offset = offset.saturating_add(last.wrapping_sub(first).wrapping_add(1));
        }
        position
    }

    fn replacement(&self, mut position: u64) -> Option<u64> {
        for (first, last) in self.ranges.iter() {
            let width = last.wrapping_sub(first).wrapping_add(1);
            if position < width {
                return Some(first.wrapping_add(position));
            }
            position = position.wrapping_sub(width);
        }
        self.last
    }
}

/// # Safety
///
/// The native caller keeps the receiver, both operands, and environment live
/// across Ruby calls and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_translate_string(
    env: *mut c_void, receiver: *mut c_void, from: Value, to: Value, squeeze: bool, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let copy = if inplace {
            Value::NIL
        } else {
            copy_string_span(receiver, 0, unsafe { crate::string_object::string_length_at(receiver) }, native_exception)?
        };
        let source = if inplace { receiver } else { copy.to_bits() as *mut c_void };
        let from = coerce_string(env, from, native_exception)?;
        let to = coerce_string(env, to, native_exception)?;
        let length = unsafe { crate::string_object::string_length_at(source) };
        if length == 0 {
            return Ok(copy);
        }

        let from_encoding = compatible_string_encoding(env, source, from, native_exception)?;
        let to_encoding = compatible_string_encoding(env, source, to, native_exception)?;
        let encoding = if from_encoding == to_encoding {
            from_encoding
        } else {
            compatible_string_encoding(env, from, to, native_exception)?
        };
        let mut source_alphabet = SelectorReader { env, string: from, offset: 0, native_exception };
        let complement = source_alphabet.consume_negation()?;
        let source_alphabet = TranslationAlphabet::read(&mut source_alphabet, u64::MAX)?;
        let mut target_alphabet = SelectorReader { env, string: to, offset: 0, native_exception };
        let limit = if complement { u64::MAX } else { source_alphabet.length };
        let target_alphabet = TranslationAlphabet::read(&mut target_alphabet, limit)?;
        let mut detail = 0;
        if inplace {
            let status = unsafe { nat_rust_prepare_string_trim(env, source, false, true, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }

        let original_encoding = unsafe { crate::string_object::string_encoding(source) };
        let output_encoding = if unsafe { crate::string_object::string_length_at(to) } == 0 { original_encoding } else { encoding };
        // Squeezing can install the negotiated encoding even without a match.
        let mut changed = squeeze && original_encoding != output_encoding;
        let mut output = Value::NIL;
        let mut reader = SelectorReader { env, string: source, offset: 0, native_exception };
        let mut run_start = 0;
        let mut previous = None;
        while reader.offset < length {
            let start = reader.offset;
            let Some(codepoint) = reader.next()? else { break };
            let position = source_alphabet.position(codepoint);
            if position.is_some() == complement {
                previous = None;
                continue;
            }
            changed = true;
            if output.is_nil() {
                output = allocate_sized_string(0, output_encoding, native_exception)?.0;
            }
            let destination = output.to_bits() as *mut c_void;
            append_string_span(env, destination, source, run_start, start.wrapping_sub(run_start), native_exception)?;
            let replacement = if complement { target_alphabet.last } else { target_alphabet.replacement(position.unwrap_or(0)) };
            if let Some(character) = replacement {
                if !squeeze || previous != replacement {
                    let status = unsafe { nat_rust_append_translated_codepoint(destination, character, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
            }
            previous = replacement;
            run_start = reader.offset;
        }
        if !changed {
            return Ok(copy);
        }
        if output.is_nil() {
            output = allocate_sized_string(0, output_encoding, native_exception)?.0;
        }
        let destination = output.to_bits() as *mut c_void;
        append_string_span(env, destination, source, run_start, length.wrapping_sub(run_start), native_exception)?;
        if inplace {
            let status = unsafe { nat_rust_replace_string_contents(env, receiver, destination, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        }
        Ok(output)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the receiver and argument frame live across coercion
/// and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_select_string_characters(
    env: *mut c_void, receiver: *mut c_void, args: *const c_void, count: usize,
    operation: SelectorOperation, inplace: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let length = unsafe { crate::string_object::string_length_at(receiver) };
        let counting = matches!(operation, SelectorOperation::Count);
        let deleting = matches!(operation, SelectorOperation::Delete);
        if deleting && length == 0 {
            return if inplace { Ok(Value::NIL) } else { copy_string_span(receiver, 0, 0, native_exception) };
        }
        if count == 0 && (counting || deleting) {
            let message = crate::errors::Part::Text(b"wrong number of arguments (given 0, expected 1+)");
            return crate::errors::raise(env, c"ArgumentError", &[message], native_exception);
        }
        if inplace {
            let status = unsafe { nat_rust_prepare_string_trim(env, receiver, false, true, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }

        // A non-bang edit works on the contents from before selector coercion.
        let copy = if !counting && !inplace && count != 0 {
            copy_string_span(receiver, 0, length, native_exception)?
        } else {
            Value::NIL
        };
        let source = if copy.is_nil() { receiver } else { copy.to_bits() as *mut c_void };
        let mut selectors = SelectorIntersection(null_mut());
        let mut index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let selector = coerce_string(env, argument, native_exception)?;
            compatible_string_encoding(env, source, selector, native_exception)?;
            let mut set = SelectorSet::parse(env, selector, native_exception)?;
            set.next = selectors.0;
            selectors.0 = allocate(set);
            index = index.wrapping_add(1);
        }

        let length = unsafe { crate::string_object::string_length_at(source) };
        let mut reader = SelectorReader { env, string: source, offset: 0, native_exception };
        let mut previous = None;
        let mut total = 0usize;
        let mut retained = 0usize;
        let mut output = None;
        while reader.offset < length {
            let start = reader.offset;
            let Some(codepoint) = reader.next()? else { break };
            let width = reader.offset.wrapping_sub(start);
            let selected = selectors.contains(codepoint);
            if counting {
                total = total.wrapping_add(usize::from(selected));
                continue;
            }
            let omitted = selected && (deleting || previous == Some(codepoint));
            previous = Some(codepoint);
            if omitted && output.is_none() {
                let encoding = unsafe { crate::string_object::string_encoding(source) };
                let (result, bytes) = allocate_sized_string(length, encoding, native_exception)?;
                unsafe { memcpy(bytes.cast(), crate::string_object::string_bytes_address(source).cast(), retained) };
                output = Some((result, bytes));
            }
            if !omitted {
                if let Some((_, bytes)) = output {
                    unsafe { memcpy(bytes.add(retained).cast(), crate::string_object::string_bytes_address(source).add(start).cast(), width) };
                }
                retained = retained.wrapping_add(width);
            }
        }
        if counting {
            return Ok(Value::from_nonnegative_fixnum(total));
        }
        let Some((result, _)) = output else {
            if inplace {
                return Ok(Value::NIL);
            }
            return if copy.is_nil() { copy_string_span(source, 0, length, native_exception) } else { Ok(copy) };
        };
        let result_string = result.to_bits() as *mut c_void;
        unsafe { nat_rust_truncate_string(result_string, retained) };
        if inplace {
            let status = unsafe { nat_rust_replace_string_contents(env, receiver, result_string, native_exception, &mut detail) };
            return read_value_outcome(status, detail);
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

extern "C" {
}

fn check_scrub_replacement(
    env: *mut c_void, encoding: *mut c_void, replacement: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_check_scrub_replacement(env, encoding, replacement, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn append_string_span(
    env: *mut c_void, output: *mut c_void, input: *mut c_void, start: usize, length: usize,
    native_exception: *mut c_void,
) -> RubyResult<()> {
    if length == 0 {
        return Ok(());
    }
    joined_string_size(env, unsafe { crate::string_object::string_length_at(output) }, length, native_exception)?;
    let mut detail = 0;
    let status = unsafe { nat_rust_append_string_span(output, input, start, length, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

// Keep these bits in sync with string_object.cpp.
const QUOTE_ASCII_COMPATIBLE: u8 = 1;
const QUOTE_DUMMY: u8 = 2;
const QUOTE_UNICODE: u8 = 4;
const QUOTE_UTF8: u8 = 8;

extern "C" {
    fn nat_rust_inspect_encoding() -> *mut c_void;
    pub(crate) fn nat_rust_binary_encoding() -> *mut c_void;
}

struct QuotedOutput {
    env: *mut c_void,
    string: *mut c_void,
    native_exception: *mut c_void,
}

impl QuotedOutput {
    fn append(&self, bytes: &[u8]) -> RubyResult<()> {
        self.append_bytes(bytes.as_ptr(), bytes.len())
    }

    fn append_bytes(&self, bytes: *const u8, length: usize) -> RubyResult<()> {
        joined_string_size(self.env, unsafe { crate::string_object::string_length_at(self.string) }, length, self.native_exception)?;
        let mut detail = 0;
        let status = unsafe {
            nat_rust_append_string_bytes(self.string, bytes, length, self.native_exception, &mut detail)
        };
        read_outcome(status, detail).map(|_| ())
    }

    fn span(&self, source: *mut c_void, begin: usize, end: usize) -> RubyResult<()> {
        append_string_span(self.env, self.string, source, begin, end.wrapping_sub(begin), self.native_exception)
    }

    fn hex_escape(&self, mut codepoint: u32, unicode: bool) -> RubyResult<()> {
        let mut digits = [0u8; 8];
        let mut count = 0usize;
        let minimum = if unicode && codepoint <= 0xFFFF { 4 } else { 2 };
        let braces = codepoint > if unicode { 0xFFFF } else { 0xFF };
        while codepoint != 0 || count < minimum {
            let nibble = (codepoint & 15) as u8;
            let digit = if nibble < 10 { b'0'.wrapping_add(nibble) } else { b'A'.wrapping_add(nibble.wrapping_sub(10)) };
            unsafe { digits.as_mut_ptr().add(7usize.wrapping_sub(count)).write(digit) };
            codepoint >>= 4;
            count = count.wrapping_add(1);
        }
        let mut escape = [0u8; 12];
        escape[0] = b'\\';
        escape[1] = if unicode { b'u' } else { b'x' };
        let mut length = 2usize;
        if braces {
            escape[2] = b'{';
            length = 3;
        }
        unsafe {
            memcpy(escape.as_mut_ptr().add(length).cast(), digits.as_ptr().add(8usize.wrapping_sub(count)).cast(), count);
            length = length.wrapping_add(count);
            if braces {
                escape.as_mut_ptr().add(length).write(b'}');
                length = length.wrapping_add(1);
            }
            self.append_bytes(escape.as_ptr(), length)
        }
    }
}

fn escape_control(codepoint: u32) -> Option<u8> {
    match codepoint {
        7 => Some(b'a'),
        8 => Some(b'b'),
        9 => Some(b't'),
        10 => Some(b'n'),
        11 => Some(b'v'),
        12 => Some(b'f'),
        13 => Some(b'r'),
        27 => Some(b'e'),
        _ => None,
    }
}

extern "C" {
}

// Onigmo's maximum encoded codepoint width. The native caller allocates
// this many extra bytes for a leading carry.
const SUCCESSOR_MAX_WIDTH: usize = 7;

#[derive(Clone, Copy)]
struct SuccessorCharacter {
    bytes: [u8; SUCCESSOR_MAX_WIDTH],
    width: usize,
}

#[derive(PartialEq)]
enum SuccessorStep {
    Advanced,
    Wrapped,
    Invalid,
}

enum AlphanumericSuccessor {
    Advance(SuccessorCharacter),
    Carry(SuccessorCharacter, SuccessorCharacter),
    Skip,
}

impl SuccessorCharacter {
    fn first_byte(&self) -> u8 {
        unsafe { self.bytes.as_ptr().read() }
    }

    fn codepoint(&self, encoding: *const c_void) -> u32 {
        unsafe { nat_rust_succ_codepoint(encoding, self.bytes.as_ptr(), self.width) }
    }

    fn kind(&self, encoding: *const c_void) -> u8 {
        unsafe { nat_rust_succ_character_kind(encoding, self.codepoint(encoding)) }
    }

    fn step_codepoint(&mut self, encoding: *const c_void, forward: bool) -> SuccessorStep {
        let codepoint = self.codepoint(encoding);
        let next = if forward { codepoint.checked_add(1) } else { codepoint.checked_sub(1) };
        let Some(next) = next else { return SuccessorStep::Invalid };
        let width = unsafe { nat_rust_succ_codepoint_bytes(encoding, next, self.bytes.as_mut_ptr(), self.width as c_int) };
        if width <= 0 {
            SuccessorStep::Invalid
        } else if width as usize != self.width {
            SuccessorStep::Wrapped
        } else if self.is_complete(encoding) {
            SuccessorStep::Advanced
        } else {
            SuccessorStep::Invalid
        }
    }

    fn is_complete(&self, encoding: *const c_void) -> bool {
        unsafe { nat_rust_succ_character_length(encoding, self.bytes.as_ptr(), self.width) == self.width as c_int }
    }

    fn step_bytes(&mut self, encoding: *const c_void, forward: bool) -> SuccessorStep {
        let wrap = if forward { u8::MIN } else { u8::MAX };
        let limit = !wrap;
        let bytes = self.bytes.as_mut_ptr();
        loop {
            let mut offset = self.width;
            loop {
                if offset == 0 {
                    return SuccessorStep::Wrapped;
                }
                offset = offset.wrapping_sub(1);
                let position = unsafe { bytes.add(offset) };
                let byte = unsafe { position.read() };
                if byte == limit {
                    unsafe { position.write(wrap) };
                } else {
                    let next = if forward { byte.wrapping_add(1) } else { byte.wrapping_sub(1) };
                    unsafe { position.write(next) };
                    break;
                }
            }
            let width = unsafe { nat_rust_succ_character_length(encoding, bytes, self.width) };
            if width == self.width as c_int {
                return SuccessorStep::Advanced;
            }
            let invalid = -1;
            let skip_prefix = if width > 0 && (width as usize) < self.width {
                // Only a shorter character fits this prefix.
                width as usize
            } else if width == invalid {
                // Skip all values sharing the shortest invalid prefix.
                let mut prefix = 1usize;
                while prefix < self.width && unsafe { nat_rust_succ_character_length(encoding, bytes, prefix) } != invalid {
                    prefix = prefix.wrapping_add(1);
                }
                prefix
            } else {
                self.width
            };
            unsafe {
                memset(bytes.add(skip_prefix).cast(), c_int::from(limit), self.width.wrapping_sub(skip_prefix));
            }
        }
    }

    fn step(&mut self, input: &SuccessorInput, forward: bool) -> SuccessorStep {
        if input.ascii_only {
            let byte = self.first_byte();
            let limit = if forward { 127 } else { 0 };
            if byte == limit {
                unsafe { self.bytes.as_mut_ptr().write(if forward { 0 } else { 127 }) };
                return SuccessorStep::Wrapped;
            }
            let next = if forward { byte.wrapping_add(1) } else { byte.wrapping_sub(1) };
            unsafe { self.bytes.as_mut_ptr().write(next) };
            SuccessorStep::Advanced
        } else if input.wide {
            self.step_codepoint(input.encoding, forward)
        } else {
            self.step_bytes(input.encoding, forward)
        }
    }

    fn alphanumeric(self, input: &SuccessorInput) -> AlphanumericSuccessor {
        let kind = self.kind(input.encoding);
        if kind == 0 {
            return AlphanumericSuccessor::Skip;
        }
        let mut candidate = self;
        // Honor a single gap within an alphabet, such as U+03A2 in Greek.
        let mut attempts = 0u8;
        while attempts < 2 {
            if candidate.step(input, true) != SuccessorStep::Advanced {
                break;
            }
            if candidate.kind(input.encoding) == kind {
                return AlphanumericSuccessor::Advance(candidate);
            }
            attempts = attempts.wrapping_add(1);
        }
        let mut lowest = self;
        let mut has_predecessor = false;
        loop {
            let mut previous = lowest;
            if previous.step(input, false) != SuccessorStep::Advanced || previous.kind(input.encoding) != kind {
                break;
            }
            lowest = previous;
            has_predecessor = true;
        }
        if !has_predecessor {
            return AlphanumericSuccessor::Skip;
        }
        let mut carry = lowest;
        if kind == 2 {
            carry.step(input, true);
        }
        AlphanumericSuccessor::Carry(lowest, carry)
    }

    unsafe fn write(self, destination: *mut u8) {
        unsafe { memcpy(destination.cast(), self.bytes.as_ptr().cast(), self.width) };
    }
}

struct SuccessorInput {
    source: *const u8,
    length: usize,
    encoding: *const c_void,
    wide: bool,
    ascii_only: bool,
}

impl SuccessorInput {
    fn previous(&self, offset: &mut usize) -> Option<SuccessorCharacter> {
        let end = *offset;
        *offset = unsafe { nat_rust_succ_previous_character(self.encoding, self.source, self.length, end) };
        let bytes = unsafe { self.source.add(*offset) };
        if self.ascii_only && !unsafe { bytes.read() }.is_ascii() {
            return None;
        }
        let available = end.wrapping_sub(*offset);
        let width = unsafe { nat_rust_succ_character_length(self.encoding, bytes, available) };
        if width <= 0 || width as usize > available || width as usize > SUCCESSOR_MAX_WIDTH {
            return None;
        }
        let width = width as usize;
        let mut character = SuccessorCharacter { bytes: [0; SUCCESSOR_MAX_WIDTH], width };
        unsafe { memcpy(character.bytes.as_mut_ptr().cast(), bytes.cast(), width) };
        Some(character)
    }

    fn write_successor(&self, output: *mut u8) -> usize {
        let mut offset = self.length;
        let mut carry = None;
        let mut separated = false;
        while offset != 0 {
            let Some(character) = self.previous(&mut offset) else { continue };
            let byte = character.first_byte();
            if let Some((_, _, carried_byte)) = carry {
                if separated && ((byte.is_ascii_digit() && u8::is_ascii_alphabetic(&carried_byte))
                    || (byte.is_ascii_alphabetic() && u8::is_ascii_digit(&carried_byte)))
                {
                    break;
                }
            }
            match character.alphanumeric(self) {
                AlphanumericSuccessor::Advance(next) => {
                    unsafe { next.write(output.add(offset)) };
                    return self.length;
                }
                AlphanumericSuccessor::Carry(next, overflow) => {
                    unsafe { next.write(output.add(offset)) };
                    carry = Some((offset, overflow, byte));
                    separated = false;
                }
                AlphanumericSuccessor::Skip => separated = true,
            }
        }
        if let Some((position, character, _)) = carry {
            return self.insert_carry(output, position, character);
        }

        let mut default_carry = SuccessorCharacter { bytes: [0; SUCCESSOR_MAX_WIDTH], width: 1 };
        unsafe { default_carry.bytes.as_mut_ptr().write(1) };
        let mut carry_position = 0;
        offset = self.length;
        while offset != 0 {
            let Some(character) = self.previous(&mut offset) else { continue };
            let mut next = character;
            match next.step(self, true) {
                SuccessorStep::Advanced => {
                    unsafe { next.write(output.add(offset)) };
                    return self.length;
                }
                SuccessorStep::Wrapped => {
                    if !next.is_complete(self.encoding) {
                        next.step(self, true);
                    }
                    unsafe { next.write(output.add(offset)) };
                }
                SuccessorStep::Invalid => next = character,
            }
            if self.wide {
                default_carry = next;
            }
            carry_position = offset;
        }
        self.insert_carry(output, carry_position, default_carry)
    }

    fn insert_carry(&self, output: *mut u8, position: usize, character: SuccessorCharacter) -> usize {
        unsafe {
            let tail = output.add(position);
            memmove(tail.add(character.width).cast(), tail.cast(), self.length.wrapping_sub(position));
            character.write(tail);
        }
        self.length.wrapping_add(character.width)
    }
}

/// # Safety
///
/// The source and output must be disjoint and valid for the duration of the
/// call. The output must have room for the source and one extra character.
#[no_mangle]
unsafe extern "C" fn nat_rust_successive_string(
    source: *const u8, length: usize, encoding: *const c_void, wide: bool, ascii_only: bool, output: *mut u8,
) -> usize {
    if length == 0 {
        return 0;
    }
    unsafe { memcpy(output.cast(), source.cast(), length) };
    SuccessorInput { source, length, encoding, wide, ascii_only }.write_successor(output)
}

extern "C" {
    pub(crate) fn nat_rust_ascii_encoding() -> *mut c_void;
}

fn is_decimal_string(string: *mut c_void, length: usize) -> bool {
    if length == 0 || !unsafe { nat_rust_regexp_ascii_compatible(crate::string_object::string_encoding(string)) } {
        return false;
    }
    let bytes = unsafe { crate::string_object::string_bytes_address(string) };
    let mut offset = 0usize;
    while offset < length {
        if !unsafe { bytes.add(offset).read() }.is_ascii_digit() {
            return false;
        }
        offset = offset.wrapping_add(1);
    }
    true
}

fn significant_digits(string: *mut c_void) -> (*const u8, usize) {
    let mut length = unsafe { crate::string_object::string_length_at(string) };
    let mut bytes = unsafe { crate::string_object::string_bytes_address(string) };
    while length != 0 && unsafe { bytes.read() } == b'0' {
        bytes = unsafe { bytes.add(1) };
        length = length.wrapping_sub(1);
    }
    (bytes, length)
}

fn increment_decimal_string(string: *mut c_void, length: usize, native_exception: *mut c_void) -> RubyResult<*mut c_void> {
    let bytes = unsafe { crate::string_object::string_bytes_address(string).cast_mut() };
    let mut offset = length;
    while offset > 0 {
        offset = offset.wrapping_sub(1);
        let digit = unsafe { bytes.add(offset) };
        let byte = unsafe { digit.read() };
        if byte != b'9' {
            unsafe { digit.write(byte.wrapping_add(1)) };
            return Ok(string);
        }
        unsafe { digit.write(b'0') };
    }
    let encoding = unsafe { crate::string_object::string_encoding(string) };
    let (result, bytes) = allocate_sized_string(length.wrapping_add(1), encoding, native_exception)?;
    unsafe {
        bytes.write(b'1');
        memset(bytes.add(1).cast(), c_int::from(b'0'), length);
    }
    Ok(result.to_bits() as *mut c_void)
}

fn iterate_decimal_strings(
    begin: *mut c_void, end: *mut c_void, exclusive: bool, native_exception: *mut c_void,
    visit: &mut impl FnMut(Value) -> RubyResult<Option<Value>>,
) -> RubyResult<Option<Value>> {
    let length = unsafe { crate::string_object::string_length_at(begin) };
    let encoding = unsafe { nat_rust_ascii_encoding() };
    let (digits, bytes) = allocate_sized_string(length, encoding, native_exception)?;
    unsafe { memcpy(bytes.cast(), crate::string_object::string_bytes_address(begin).cast(), length) };
    let mut current = digits.to_bits() as *mut c_void;
    let limit = if end.is_null() {
        end
    } else {
        let length = unsafe { crate::string_object::string_length_at(end) };
        copy_string_span(end, 0, length, native_exception)?.to_bits() as *mut c_void
    };

    loop {
        let order = if limit.is_null() {
            Ordering::Less
        } else {
            let (left, left_len) = significant_digits(current);
            let (right, right_len) = significant_digits(limit);
            match left_len.cmp(&right_len) {
                Ordering::Equal => byte_order(left, left_len, right, right_len),
                order => order,
            }
        };
        if order == Ordering::Greater || (exclusive && order == Ordering::Equal) {
            return Ok(None);
        }
        let len = unsafe { crate::string_object::string_length_at(current) };
        let value = copy_string_span(current, 0, len, native_exception)?;
        if let Some(stop) = visit(value)? {
            return Ok(Some(stop));
        }
        if order == Ordering::Equal {
            return Ok(None);
        }
        current = increment_decimal_string(current, len, native_exception)?;
    }
}

fn iterate_ascii_bytes(
    mut current: u8, end: u8, encoding: *mut c_void, exclusive: bool, native_exception: *mut c_void,
    visit: &mut impl FnMut(Value) -> RubyResult<Option<Value>>,
) -> RubyResult<Option<Value>> {
    while current < end || (current == end && !exclusive) {
        let (value, bytes) = allocate_sized_string(1, encoding, native_exception)?;
        unsafe { bytes.write(current) };
        if let Some(stop) = visit(value)? {
            return Ok(Some(stop));
        }
        current = current.wrapping_add(1);
    }
    Ok(None)
}

fn upto_successor(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { string_upto_successor(env, string, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

pub(crate) fn iterate_string_range(
    env: *mut c_void, begin: *mut c_void, end: *mut c_void, exclusive: bool, native_exception: *mut c_void,
    mut visit: impl FnMut(Value) -> RubyResult<Option<Value>>,
) -> RubyResult<Option<Value>> {
    let begin_len = unsafe { crate::string_object::string_length_at(begin) };
    let bounded = !end.is_null();
    if bounded {
        let encoding = compatible_string_encoding(env, begin, end, native_exception)?;
        let end_len = unsafe { crate::string_object::string_length_at(end) };
        if begin_len == 1 && end_len == 1
            && unsafe { nat_rust_regexp_ascii_compatible(crate::string_object::string_encoding(begin))
                && nat_rust_regexp_ascii_compatible(crate::string_object::string_encoding(end)) }
        {
            let first = unsafe { crate::string_object::string_bytes_address(begin).read() };
            let last = unsafe { crate::string_object::string_bytes_address(end).read() };
            if first.is_ascii() && last.is_ascii() {
                return iterate_ascii_bytes(first, last, encoding, exclusive, native_exception, &mut visit);
            }
        }
        if is_decimal_string(begin, begin_len) && is_decimal_string(end, end_len) {
            return iterate_decimal_strings(begin, end, exclusive, native_exception, &mut visit);
        }
        let order = string_byte_order(begin, end);
        if order == Ordering::Greater || (exclusive && order == Ordering::Equal) {
            return Ok(None);
        }
    } else if is_decimal_string(begin, begin_len) {
        return iterate_decimal_strings(begin, end, exclusive, native_exception, &mut visit);
    }

    // The successor can run Ruby code. Compute it before yielding the
    // mutable current value and keep Ruby handles across the callback.
    let after_end = if bounded { upto_successor(env, end, native_exception)? } else { Value::NIL };
    let mut current = copy_string_span(begin, 0, unsafe { crate::string_object::string_length_at(begin) }, native_exception)?.to_bits() as *mut c_void;
    let end_value = Value::from_bits(end as u64);
    loop {
        if bounded && unsafe { nat_rust_string_eql(current, after_end) } {
            break;
        }
        let last = bounded && unsafe { nat_rust_string_eql(current, end_value) };
        if exclusive && last {
            break;
        }
        let next = if last { Value::NIL } else { upto_successor(env, current, native_exception)? };
        if let Some(stop) = visit(Value::from_bits(current as u64))? {
            return Ok(Some(stop));
        }
        if bounded && next.is_nil() {
            break;
        }
        current = coerce_string(env, next, native_exception)?;
        let length = unsafe { crate::string_object::string_length_at(current) };
        if length == 0 || (bounded && length > unsafe { crate::string_object::string_length_at(end) }) {
            break;
        }
    }
    Ok(None)
}

/// # Safety
///
/// The caller keeps the environment, arguments, and optional block live
/// across Ruby calls and supplies initialized outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_upto(
    env: *mut c_void, source: *mut c_void, target: Value, exclusive: Value, has_exclusive: bool, block: *mut c_void,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if block.is_null() {
            let mut detail = 0;
            let status = unsafe {
                nat_rust_string_upto_enumerator(env, source, target, exclusive, has_exclusive, native_exception, &mut detail)
            };
            return read_value_outcome(status, detail);
        }
        let end = coerce_string(env, target, native_exception)?;
        let mut block = unsafe { Block::new(env, block, native_exception) };
        iterate_string_range(env, source, end, exclusive.is_truthy(), native_exception, |item| {
            block.run(&[item])?;
            Ok(None)
        })?;
        Ok(Value::from_bits(source as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn hex_digit(byte: u8) -> Option<u32> {
    match byte.to_ascii_lowercase() {
        b'0'..=b'9' => Some(u32::from(byte.wrapping_sub(b'0'))),
        byte @ b'a'..=b'f' => Some(u32::from(byte.wrapping_sub(b'a').wrapping_add(10))),
        _ => None,
    }
}

// The caller has room for the encoded character. Keeping this encoder here
// avoids bringing the panic path of char::encode_utf8 into the object-only build.
pub(crate) unsafe fn write_utf8_character(character: char, output: *mut u8) -> usize {
    unsafe { nat_rust_write_utf8_codepoint(character as u32, output) }
}

/// # Safety
///
/// The caller supplies room for four bytes and a codepoint below 0x200000.
/// Callers that require Unicode scalar values validate before encoding.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_write_utf8_codepoint(codepoint: u32, output: *mut u8) -> usize {
    let continuation = |bits| 0x80 | (bits as u8 & 0x3f);
    unsafe {
        if codepoint < 0x80 {
            output.write(codepoint as u8);
            1
        } else if codepoint < 0x800 {
            output.write(0xc0 | (codepoint >> 6) as u8);
            output.add(1).write(continuation(codepoint));
            2
        } else if codepoint < 0x10000 {
            output.write(0xe0 | (codepoint >> 12) as u8);
            output.add(1).write(continuation(codepoint >> 6));
            output.add(2).write(continuation(codepoint));
            3
        } else {
            output.write(0xf0 | (codepoint >> 18) as u8);
            output.add(1).write(continuation(codepoint >> 12));
            output.add(2).write(continuation(codepoint >> 6));
            output.add(3).write(continuation(codepoint));
            4
        }
    }
}

// Keep these tags in sync with string_object.cpp.
#[repr(u8)]
#[derive(Clone, Copy)]
enum UndumpError {
    NonAscii,
    NullByte,
    InvalidWrapper,
    Unterminated,
    InvalidEscape,
    InvalidHex,
    InvalidUnicode,
    InvalidCodepoint,
    LargeCodepoint,
    UnicodeWithEncoding,
}

extern "C" {
    fn nat_rust_undump_utf8_encoding() -> *mut c_void;
}

struct DumpReader {
    bytes: *const u8,
    length: usize,
    offset: usize,
}

impl DumpReader {
    fn peek(&self) -> Option<u8> {
        (self.offset < self.length).then(|| unsafe { self.bytes.add(self.offset).read() })
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.offset = self.offset.wrapping_add(1);
        Some(byte)
    }

    fn consume(&mut self, prefix: &[u8]) -> bool {
        if prefix.len() > self.length.wrapping_sub(self.offset) {
            return false;
        }
        let matched = unsafe { memcmp(self.bytes.add(self.offset).cast(), prefix.as_ptr().cast(), prefix.len()) == 0 };
        if matched {
            self.offset = self.offset.wrapping_add(prefix.len());
        }
        matched
    }

    fn fixed_hex(&mut self, width: usize, error: UndumpError) -> Result<u32, UndumpError> {
        let mut value = 0;
        let mut index = 0;
        while index < width {
            let digit = self.next().and_then(hex_digit).ok_or(error)?;
            value = (value << 4) | digit;
            index = index.wrapping_add(1);
        }
        Ok(value)
    }

    fn suffix(&mut self, unicode: bool) -> Result<Option<(usize, usize)>, UndumpError> {
        if self.offset == self.length {
            return Ok(None);
        }
        self.consume(b".dup");
        if !self.consume(b".force_encoding(\"") || self.offset == self.length {
            return Err(UndumpError::InvalidWrapper);
        }
        if unicode {
            return Err(UndumpError::UnicodeWithEncoding);
        }
        let start = self.offset;
        while let Some(byte) = self.next() {
            if byte == b'"' {
                let width = self.offset.wrapping_sub(start).wrapping_sub(1);
                if self.next() != Some(b')') || self.offset != self.length {
                    break;
                }
                return Ok(Some((start, width)));
            }
        }
        Err(UndumpError::InvalidWrapper)
    }
}

struct UndumpedBytes {
    bytes: *mut u8,
    length: usize,
}

impl UndumpedBytes {
    fn push(&mut self, byte: u8) {
        unsafe { self.bytes.add(self.length).write(byte) };
        self.length = self.length.wrapping_add(1);
    }

    fn push_codepoint(&mut self, codepoint: u32) -> Result<(), UndumpError> {
        if codepoint > 0x10FFFF {
            return Err(UndumpError::LargeCodepoint);
        }
        let character = char::from_u32(codepoint).ok_or(UndumpError::InvalidCodepoint)?;
        let width = unsafe { write_utf8_character(character, self.bytes.add(self.length)) };
        self.length = self.length.wrapping_add(width);
        Ok(())
    }
}

fn dump_whitespace(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == b'\x0b'
}

fn undump_unicode(reader: &mut DumpReader, output: &mut UndumpedBytes) -> Result<(), UndumpError> {
    if !reader.consume(b"{") {
        return output.push_codepoint(reader.fixed_hex(4, UndumpError::InvalidUnicode)?);
    }
    loop {
        while reader.peek().is_some_and(dump_whitespace) {
            reader.next();
        }
        if reader.consume(b"}") {
            return Ok(());
        }
        let mut value = 0;
        let mut digits = 0u8;
        while let Some(digit) = reader.peek().and_then(hex_digit) {
            if digits == 6 {
                return Err(UndumpError::InvalidUnicode);
            }
            value = (value << 4) | digit;
            digits = digits.wrapping_add(1);
            reader.next();
        }
        if digits == 0 {
            return Err(UndumpError::InvalidUnicode);
        }
        output.push_codepoint(value)?;
    }
}

struct ParsedDump {
    length: usize,
    unicode: bool,
    encoding_name: Option<(usize, usize)>,
}

// The native caller supplies an output buffer as long as the ASCII input.
// Every decoded escape consumes at least as many bytes as it emits.
fn parse_dump(reader: &mut DumpReader, output: *mut u8) -> Result<ParsedDump, UndumpError> {
    let mut unicode = false;
    let mut output = UndumpedBytes { bytes: output, length: 0 };
    loop {
        match reader.next().ok_or(UndumpError::Unterminated)? {
            b'"' => break,
            b'\\' => match reader.next().ok_or(UndumpError::InvalidEscape)? {
                b'a' => output.push(7),
                b'b' => output.push(8),
                b't' => output.push(9),
                b'n' => output.push(10),
                b'v' => output.push(11),
                b'f' => output.push(12),
                b'r' => output.push(13),
                b'e' => output.push(27),
                byte @ (b'"' | b'\\' | b'#') => output.push(byte),
                b'x' => output.push(reader.fixed_hex(2, UndumpError::InvalidHex)? as u8),
                b'u' => {
                    undump_unicode(reader, &mut output)?;
                    unicode = true;
                }
                byte => {
                    output.push(b'\\');
                    output.push(byte);
                }
            },
            byte => output.push(byte),
        }
    }
    let encoding_name = reader.suffix(unicode)?;
    Ok(ParsedDump { length: output.length, unicode, encoding_name })
}

fn check_dump_bytes(source: *mut c_void, length: usize) -> Result<(), UndumpError> {
    let bytes = unsafe { crate::string_object::string_bytes_address(source) };
    let mut index = 0;
    let mut null = false;
    while index < length {
        let byte = unsafe { bytes.add(index).read() };
        if !byte.is_ascii() {
            return Err(UndumpError::NonAscii);
        }
        null |= byte == 0;
        index = index.wrapping_add(1);
    }
    if null { Err(UndumpError::NullByte) } else { Ok(()) }
}

fn undump_error(env: *mut c_void, error: UndumpError, native_exception: *mut c_void) -> RubyResult<Value> {
    let message: &[u8] = match error {
        UndumpError::NonAscii => b"non-ASCII character detected",
        UndumpError::NullByte => b"string contains null byte",
        UndumpError::InvalidWrapper => b"invalid dumped string; not wrapped with '\"' nor '\"...\".force_encoding(\"...\")' form",
        UndumpError::Unterminated => b"unterminated dumped string",
        UndumpError::InvalidEscape => b"invalid escape",
        UndumpError::InvalidHex => b"invalid hex escape",
        UndumpError::InvalidUnicode => b"invalid Unicode escape",
        UndumpError::InvalidCodepoint => b"invalid Unicode codepoint",
        UndumpError::LargeCodepoint => b"invalid Unicode codepoint (too large)",
        UndumpError::UnicodeWithEncoding => b"dumped string contained Unicode escape but used force_encoding",
    };
    crate::errors::raise(env, c"RuntimeError", &[crate::errors::Part::Text(message)], native_exception)
}

/// # Safety
///
/// The environment and input must be live across allocation, and both
/// outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_undump_string(
    env: *mut c_void, source: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe { nat_rust_undump_incompatible_encoding(env, source, native_exception, &mut detail) };
        read_outcome(status, detail)?;
        let length = unsafe { crate::string_object::string_length_at(source) };
        if let Err(error) = check_dump_bytes(source, length) {
            return undump_error(env, error, native_exception);
        }
        if length < 2 || unsafe { crate::string_object::string_bytes_address(source).read() } != b'"' {
            return undump_error(env, UndumpError::InvalidWrapper, native_exception);
        }
        let mut encoding = unsafe { crate::string_object::string_encoding(source) };
        let (result, output) = allocate_sized_string(length, encoding, native_exception)?;
        let mut reader = DumpReader { bytes: unsafe { crate::string_object::string_bytes_address(source) }, length, offset: 1 };
        let parsed = match parse_dump(&mut reader, output) {
            Ok(parsed) => parsed,
            Err(error) => return undump_error(env, error, native_exception),
        };
        if let Some((start, size)) = parsed.encoding_name {
            let name = unsafe { crate::string_object::string_bytes_address(source).add(start) };
            let found = match crate::encoding::special_encoding(name, size) {
                Some(found) => found.to_bits() as *mut c_void,
                None => crate::encoding::encoding_named(name, size),
            };
            if found.is_null() || Value::from_bits(found as u64).is_nil() {
                return crate::errors::raise(env, c"RuntimeError", &[crate::errors::Part::Text(b"dumped string has unknown encoding name")], native_exception);
            }
            encoding = found;
        } else if parsed.unicode {
            encoding = unsafe { nat_rust_undump_utf8_encoding() };
        }
        unsafe { nat_rust_finish_undump(result.to_bits() as *mut c_void, parsed.length, encoding) };
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn quote_next(source: *mut c_void, offset: &mut usize, length: usize, decode: bool, ascii_compatible: bool) -> Option<u32> {
    if *offset >= length {
        return None;
    }
    let byte = unsafe { crate::string_object::string_bytes_address(source).add(*offset).read() };
    if !decode || (ascii_compatible && byte.is_ascii()) {
        *offset = offset.wrapping_add(1);
        return Some(u32::from(byte));
    }
    let start = *offset;
    let codepoint = unsafe { quote_character(source, offset) };
    *offset = (*offset).max(start.wrapping_add(1)).min(length);
    u32::try_from(codepoint).ok()
}

/// # Safety
///
/// The environment and source string must stay live across output allocation.
/// Both outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_quote_string(
    env: *mut c_void, source: *mut c_void, dump: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = quote_string(env, source, dump, native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn quote_string(
    env: *mut c_void, source: *mut c_void, dump: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let length = unsafe { crate::string_object::string_length_at(source) };
    let encoding = unsafe { crate::string_object::string_encoding(source) };
    let flags = unsafe { nat_rust_quote_encoding_flags(encoding) };
    let suffix = dump && flags & QUOTE_ASCII_COMPATIBLE == 0;
    let target_encoding = if !dump {
        unsafe { nat_rust_inspect_encoding() }
    } else if suffix {
        unsafe { nat_rust_binary_encoding() }
    } else {
        encoding
    };
    let (result, _) = allocate_sized_string(0, target_encoding, native_exception)?;
    let output = QuotedOutput { env, string: result.to_bits() as *mut c_void, native_exception };
    output.append(b"\"")?;
    let dummy = !dump && flags & QUOTE_DUMMY != 0;
    let decode = !dump || flags & QUOTE_UTF8 != 0;
    let ascii_compatible = flags & QUOTE_ASCII_COMPATIBLE != 0;
    let mut offset = 0;
    let mut run_start = 0;
    while offset < length {
        let begin = offset;
        let codepoint = quote_next(source, &mut offset, length, decode, ascii_compatible);
        let Some(codepoint) = codepoint else {
            output.span(source, run_start, begin)?;
            let mut invalid = begin;
            while invalid < offset {
                let byte = unsafe { crate::string_object::string_bytes_address(source).add(invalid).read() };
                output.hex_escape(u32::from(byte), false)?;
                invalid = invalid.wrapping_add(1);
            }
            run_start = offset;
            continue;
        };
        let mut next = offset;
        let interpolation = codepoint == u32::from(b'#') && !dummy
            && matches!(quote_next(source, &mut next, length, decode, ascii_compatible), Some(36 | 64 | 123));
        let escaped = escape_control(codepoint).or_else(|| {
            (!dummy && (matches!(codepoint, 34 | 92) || interpolation)).then_some(codepoint as u8)
        });
        let ascii_literal = !dummy && (32..127).contains(&codepoint);
        let same_encoding_literal = !ascii_literal && !dump && !dummy && encoding == target_encoding
            && crate::onigmo::is_print(crate::onigmo::onig_encoding(unsafe { encoding_number(encoding) }), codepoint);
        if escaped.is_none() && ((ascii_literal && offset.wrapping_sub(begin) == 1) || same_encoding_literal) {
            continue;
        }
        output.span(source, run_start, begin)?;
        if let Some(escape) = escaped {
            output.append(&[b'\\', escape])?;
        } else if ascii_literal {
            output.append(&[codepoint as u8])?;
        } else {
            let unicode = flags & QUOTE_UNICODE != 0 && (!dump || flags & QUOTE_UTF8 != 0 && codepoint >= 128);
            output.hex_escape(codepoint, unicode)?;
        }
        run_start = offset;
    }
    output.span(source, run_start, length)?;
    output.append(b"\"")?;
    if suffix {
        let mut size = 0;
        let name = unsafe { nat_rust_quote_encoding_name(encoding, &mut size) };
        output.append(b".dup.force_encoding(\"")?;
        output.append_bytes(name, size)?;
        output.append(b"\")")?;
    }
    Ok(result)
}

/// # Safety
///
/// The caller keeps the receiver, block and argument alive across allocations and callbacks.
#[no_mangle]
unsafe extern "C" fn nat_rust_scrub_string(
    env: *mut c_void, string: *mut c_void, argument: Value, block: *mut c_void, inplace: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut block = if block.is_null() { None } else { Some(unsafe { Block::new(env, block, native_exception) }) };
        if block.is_some() && !argument.is_nil() {
            let message = crate::errors::Part::Text(b"both of block and replacement given");
            return crate::errors::raise(env, c"ArgumentError", &[message], native_exception);
        }
        if unsafe { nat_rust_string_valid_encoding(string) } {
            let length = unsafe { crate::string_object::string_length_at(string) };
            return if inplace { Ok(Value::NIL) } else { copy_string_span(string, 0, length, native_exception) };
        }

        let mut replacement = null_mut();
        if !argument.is_nil() {
            replacement = coerce_string(env, argument, native_exception)?;
        }
        let encoding = unsafe { crate::string_object::string_encoding(string) };
        if !replacement.is_null() {
            check_scrub_replacement(env, encoding, replacement, native_exception)?;
        } else if block.is_none() {
            let mut detail = 0;
            let status = unsafe { nat_rust_default_scrub_replacement(encoding, native_exception, &mut detail) };
            replacement = read_value_outcome(status, detail)?.to_bits() as *mut c_void;
        }

        let length = unsafe { crate::string_object::string_length_at(string) };
        let (result, _) = allocate_sized_string(0, encoding, native_exception)?;
        let output = result.to_bits() as *mut c_void;
        let mut offset = 0;
        let mut run_start = 0;
        while offset < length {
            let start = offset;
            let valid = unsafe { nat_rust_next_scrub_chunk(string, encoding, &mut offset) };
            if offset <= start || offset > length {
                offset = length;
            } else if valid {
                continue;
            }
            append_string_span(env, output, string, run_start, start.wrapping_sub(run_start), native_exception)?;
            let part = if let Some(block) = &mut block {
                let invalid = copy_string_span(string, start, offset.wrapping_sub(start), native_exception)?;
                // Keep only the address for comparison, and reload bytes for
                // the next run after the block and replacement conversion.
                let shape = string_shape(string);
                let value = block.run(&[invalid])?;
                let part = coerce_string(env, value, native_exception)?;
                if shape != string_shape(string) {
                    return string_modified(env, native_exception);
                }
                check_scrub_replacement(env, encoding, part, native_exception)?;
                part
            } else {
                replacement
            };
            let size = unsafe { crate::string_object::string_length_at(part) };
            append_string_span(env, output, part, 0, size, native_exception)?;
            run_start = offset;
        }
        append_string_span(env, output, string, run_start, length.wrapping_sub(run_start), native_exception)?;
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the receiver and argument frame live across allocation.
#[no_mangle]
unsafe extern "C" fn nat_rust_append_as_bytes(
    env: *mut c_void, receiver: *mut c_void, args: *const c_void, count: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe {
            nat_rust_prepare_string_trim(env, receiver, false, true, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        let result = Value::from_bits(receiver as u64);
        let existing = unsafe { crate::string_object::string_length_at(receiver) };
        let mut size = existing;
        let mut index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            let length = if argument.as_fixnum().is_some() || unsafe { crate::object::is_integer(argument) } {
                1
            } else if unsafe { crate::object::is_string(argument) } {
                unsafe { crate::string_object::string_length_at(argument.to_bits() as *mut c_void) }
            } else {
                use crate::errors::Part;
                let parts = [Part::Text(b"wrong argument type "), Part::ClassOf(argument), Part::Text(b" (expected String or Integer)")];
                return crate::errors::raise(env, c"TypeError", &parts, native_exception);
            };
            size = joined_string_size(env, size, length, native_exception)?;
            index = index.wrapping_add(1);
        }
        if size == existing {
            return Ok(result);
        }

        let encoding = unsafe { crate::string_object::string_encoding(receiver) };
        // Stage only the suffix so all arguments can read the original
        // receiver and the final append can reuse its existing capacity.
        let (buffer, mut output) = allocate_sized_string(size.wrapping_sub(existing), encoding, native_exception)?;
        index = 0;
        while index < count {
            let argument = unsafe { nat_rust_argument_value(args, index) };
            if unsafe { crate::object::is_string(argument) } {
                let source = argument.to_bits() as *mut c_void;
                let length = unsafe { crate::string_object::string_length_at(source) };
                if length != 0 {
                    unsafe {
                        memcpy(output.cast(), crate::string_object::string_bytes_address(source).cast(), length);
                        output = output.add(length);
                    }
                }
            } else {
                // These operands have already been checked as integers, so
                // the low-byte conversion cannot dispatch to Ruby.
                let byte = coerce_string_byte(env, argument, native_exception)?;
                unsafe {
                    output.write(byte);
                    output = output.add(1);
                }
            }
            index = index.wrapping_add(1);
        }
        append_string_with_encoding(receiver, buffer.to_bits() as *mut c_void, encoding, native_exception)?;
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn insertion_offset(string: *mut c_void, index: i64, length: usize) -> Option<usize> {
    if index == -1 {
        return Some(length);
    }
    let position = if index < 0 {
        character_count(string).checked_sub(index.unsigned_abs().wrapping_sub(1) as usize)?
    } else {
        index as usize
    };
    character_byte_offset(string, position, false)
}

/// # Safety
///
/// The caller keeps the receiver and arguments live across both coercions.
#[no_mangle]
unsafe extern "C" fn nat_rust_string_insert(
    env: *mut c_void, receiver: *mut c_void, index: Value, argument: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let index = coerce_string_index(env, index, native_exception)?;
        let operand = coerce_string(env, argument, native_exception)?;
        let length = unsafe { crate::string_object::string_length_at(receiver) };
        let Some(offset) = insertion_offset(receiver, index, length) else {
            // A negative insertion index is reported after shifting it one
            // position to refer to the insertion point.
            let reported_index = index.wrapping_add(i64::from(index < 0));
            return byte_edit_error(env, ByteEditError::Index, reported_index as u64, native_exception);
        };
        let mut detail = 0;
        let status = unsafe {
            nat_rust_prepare_string_trim(env, receiver, false, true, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;

        let count = unsafe { crate::string_object::string_length_at(operand) };
        if count == 0 {
            return Ok(Value::from_bits(receiver as u64));
        }
        if offset == length {
            append_string(env, receiver, operand, native_exception)?;
        } else {
            splice_string_bytes(env, receiver, (offset, 0), operand, (0, count), native_exception)?;
        }
        Ok(Value::from_bits(receiver as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the receiver and argument live through coercion and allocation.
#[no_mangle]
unsafe extern "C" fn nat_rust_add_strings(
    env: *mut c_void, receiver: *mut c_void, argument: Value, native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let operand = coerce_string(env, argument, native_exception)?;
        let encoding = compatible_string_encoding(env, receiver, operand, native_exception)?;
        let left = unsafe { crate::string_object::string_length_at(receiver) };
        let right = unsafe { crate::string_object::string_length_at(operand) };
        let size = joined_string_size(env, left, right, native_exception)?;
        let (result, bytes) = allocate_sized_string(size, encoding, native_exception)?;
        unsafe {
            if left != 0 {
                memcpy(bytes.cast(), crate::string_object::string_bytes_address(receiver).cast(), left);
            }
            if right != 0 {
                memcpy(bytes.add(left).cast(), crate::string_object::string_bytes_address(operand).cast(), right);
            }
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// The caller keeps the receiver, argument frame, and environment live.
#[no_mangle]
unsafe extern "C" fn nat_rust_concat_strings(
    env: *mut c_void, receiver: *mut c_void, args: *const c_void, count: usize, prepend: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let status = unsafe {
            nat_rust_prepare_string_trim(env, receiver, false, true, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        let result = Value::from_bits(receiver as u64);
        if count == 0 {
            return Ok(result);
        }

        let operand = if count == 1 {
            let argument = unsafe { nat_rust_argument_value(args, 0) };
            concat_operand(env, receiver, argument, !prepend, native_exception)?
        } else {
            // Stage a variadic append so coercion observes only changes it
            // made itself and a later error cannot expose a partial append.
            let encoding = unsafe { crate::string_object::string_encoding(receiver) };
            let (buffer, _) = allocate_sized_string(0, encoding, native_exception)?;
            let buffer = buffer.to_bits() as *mut c_void;
            let mut index = 0;
            while index < count {
                let argument = unsafe { nat_rust_argument_value(args, index) };
                let operand = concat_operand(env, buffer, argument, !prepend, native_exception)?;
                append_string(env, buffer, operand, native_exception)?;
                index = index.wrapping_add(1);
            }
            buffer
        };
        let status = unsafe {
            nat_rust_prepare_string_trim(env, receiver, false, true, native_exception, &mut detail)
        };
        read_outcome(status, detail)?;
        if prepend {
            let length = unsafe { crate::string_object::string_length_at(operand) };
            if length != 0 {
                splice_string_bytes(env, receiver, (0, 0), operand, (0, length), native_exception)?;
            }
        } else {
            append_string(env, receiver, operand, native_exception)?;
        }
        Ok(result)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn utf8_encoding() -> *mut c_void {
    unsafe { nat_rust_undump_utf8_encoding() }
}

// Copies raw bytes into a new String with the given encoding.
pub fn string_from_bytes(
    bytes: *const u8, length: usize, encoding: *mut c_void, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (string, buffer) = allocate_sized_string(length, encoding, native_exception)?;
    if length != 0 {
        unsafe { memcpy(buffer.cast(), bytes.cast(), length) };
    }
    Ok(string)
}

fn string_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    read_value_outcome(status, detail)
}

fn string_pointer(string: Value) -> *mut c_void {
    string.to_bits() as *mut c_void
}

fn second_argument(args: &crate::rust_method::MethodArgs) -> (Value, bool) {
    if args.len() > 1 { (args.get(1), true) } else { (Value::NIL, false) }
}

fn first_argument(args: &crate::rust_method::MethodArgs) -> (Value, bool) {
    if args.len() > 0 { (args.get(0), true) } else { (Value::NIL, false) }
}

fn slice_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, remove: bool, ne: *mut c_void) -> RubyResult<Value> {
    let (count, supplied) = second_argument(args);
    string_outcome(|payload| unsafe { nat_rust_slice_string(env, string_pointer(string), args.get(0), count, supplied, remove, ne, payload) })
}

fn integer_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, base: c_int, fallback: c_int, ne: *mut c_void) -> RubyResult<Value> {
    let (radix, supplied) = first_argument(args);
    string_outcome(|payload| unsafe { nat_rust_parse_string_integer(env, string_pointer(string), base, fallback, radix, supplied, ne, payload) })
}

fn match_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, block: *mut c_void, predicate: bool, ne: *mut c_void) -> RubyResult<Value> {
    let (position, supplied) = second_argument(args);
    string_outcome(|payload| unsafe { nat_rust_match_string(env, string, args.get(0), position, supplied, block, predicate, ne, payload) })
}

crate::rust_method::rust_method!(nat_rust_string_uplus, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_unary_string(env, s, false, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_uminus, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_unary_string(env, s, true, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_match_operator, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_string_match_index(env, s, args.get(0), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_slice, |env, s, args, _, _, ne| slice_method(env, s, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_string_slice_bang, |env, s, args, _, _, ne| slice_method(env, s, &args, true, ne));
crate::rust_method::rust_method!(nat_rust_string_assign_slice, |env, s, args, _, _, ne| {
    let has_count = args.len() == 3;
    let count = if has_count { args.get(1) } else { Value::NIL };
    let value = args.get(args.len().wrapping_sub(1));
    string_outcome(|p| unsafe { nat_rust_assign_string_slice(env, string_pointer(s), args.get(0), count, has_count, value, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_b, |_, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_binary_string(string_pointer(s), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_clear, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_clear_string(env, string_pointer(s), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_force_encoding, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_force_string_encoding(env, string_pointer(s), args.get(0), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_hex, |env, s, args, _, _, ne| integer_method(env, s, &args, 16, 16, ne));
crate::rust_method::rust_method!(nat_rust_string_oct, |env, s, args, _, _, ne| integer_method(env, s, &args, 0, 8, ne));
crate::rust_method::rust_method!(nat_rust_string_to_i, |env, s, args, _, _, ne| integer_method(env, s, &args, 10, 10, ne));
crate::rust_method::rust_method!(nat_rust_string_sum, |env, s, args, _, _, ne| {
    let (bits, supplied) = first_argument(&args);
    string_outcome(|p| unsafe { nat_rust_sum_string_bytes(env, string_pointer(s), bits, supplied, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_to_c, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_string_to_complex(env, s, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_to_f, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_string_to_float(env, s, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_to_r, |env, s, _, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_parse_string_rational(env, string_pointer(s), false, false, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_try_convert_method, |env, _, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_string_try_convert(env, args.get(0), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_upto_method, |env, s, args, _, block, ne| {
    let (exclusive, has_exclusive) = second_argument(&args);
    let exclusive = if has_exclusive { exclusive } else { Value::from_bool(false) };
    string_outcome(|p| unsafe { nat_rust_string_upto(env, string_pointer(s), args.get(0), exclusive, has_exclusive, block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_match_method, |env, s, args, _, block, ne| match_method(env, s, &args, block, false, ne));
crate::rust_method::rust_method!(nat_rust_string_match_p, |env, s, args, _, _, ne| match_method(env, s, &args, core::ptr::null_mut(), true, ne));
crate::rust_method::rust_method!(nat_rust_string_initialize_copy, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_replace_string(env, string_pointer(s), args.get(0), ne, p) })
});

fn case_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, operation: StringCase, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    let count = args.len().min(2) as u8;
    let first = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let second = if args.len() > 1 { args.get(1) } else { Value::NIL };
    string_outcome(|p| unsafe { nat_rust_convert_string_case(env, string_pointer(string), first, second, count, operation, inplace, ne, p) })
}

fn pad_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, alignment: StringAlignment, ne: *mut c_void) -> RubyResult<Value> {
    let (padding, supplied) = second_argument(args);
    string_outcome(|p| unsafe { nat_rust_pad_string(env, string_pointer(string), args.get(0), padding, supplied, alignment, ne, p) })
}

fn end_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, chop: bool, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    let (separator, supplied) = first_argument(args);
    string_outcome(|p| unsafe { nat_rust_remove_string_end(env, string_pointer(string), separator, supplied, chop, inplace, ne, p) })
}

fn iterate_method(env: *mut c_void, string: Value, block: *mut c_void, mode: StringIteration, collect: bool, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_iterate_string(env, string_pointer(string), block, mode, collect, ne, p) })
}

fn trim_method(env: *mut c_void, string: Value, side: TrimSide, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_trim_string(env, string_pointer(string), side, inplace, ne, p) })
}

fn affix_method(env: *mut c_void, string: Value, affix: Value, suffix: bool, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_delete_string_affix(env, string_pointer(string), affix, suffix, inplace, ne, p) })
}

fn translate_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, squeeze: bool, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_translate_string(env, string_pointer(string), args.get(0), args.get(1), squeeze, inplace, ne, p) })
}

macro_rules! string_case {
    ($export:ident, $operation:expr, $inplace:expr) => {
        crate::rust_method::rust_method!($export, |env, s, args, _, _, ne| case_method(env, s, &args, $operation, $inplace, ne));
    };
}

string_case!(nat_rust_string_upcase, StringCase::Upper, false);
string_case!(nat_rust_string_upcase_bang, StringCase::Upper, true);
string_case!(nat_rust_string_downcase, StringCase::Lower, false);
string_case!(nat_rust_string_downcase_bang, StringCase::Lower, true);
string_case!(nat_rust_string_capitalize, StringCase::Title, false);
string_case!(nat_rust_string_capitalize_bang, StringCase::Title, true);
string_case!(nat_rust_string_swapcase, StringCase::Swap, false);
string_case!(nat_rust_string_swapcase_bang, StringCase::Swap, true);
crate::rust_method::rust_method!(nat_rust_string_ljust, |env, s, args, _, _, ne| pad_method(env, s, &args, StringAlignment::Left, ne));
crate::rust_method::rust_method!(nat_rust_string_rjust, |env, s, args, _, _, ne| pad_method(env, s, &args, StringAlignment::Right, ne));
crate::rust_method::rust_method!(nat_rust_string_center, |env, s, args, _, _, ne| pad_method(env, s, &args, StringAlignment::Center, ne));
crate::rust_method::rust_method!(nat_rust_string_chomp, |env, s, args, _, _, ne| end_method(env, s, &args, false, false, ne));
crate::rust_method::rust_method!(nat_rust_string_chomp_bang, |env, s, args, _, _, ne| end_method(env, s, &args, false, true, ne));
crate::rust_method::rust_method!(nat_rust_string_chop, |env, s, args, _, _, ne| end_method(env, s, &args, true, false, ne));
crate::rust_method::rust_method!(nat_rust_string_chop_bang, |env, s, args, _, _, ne| end_method(env, s, &args, true, true, ne));
crate::rust_method::rust_method!(nat_rust_string_bytes_method, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Byte, true, ne));
crate::rust_method::rust_method!(nat_rust_string_chars_method, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Character, true, ne));
crate::rust_method::rust_method!(nat_rust_string_codepoints, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Codepoint, true, ne));
crate::rust_method::rust_method!(nat_rust_string_each_byte, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Byte, false, ne));
crate::rust_method::rust_method!(nat_rust_string_each_char, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Character, false, ne));
crate::rust_method::rust_method!(nat_rust_string_each_codepoint, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::EachCodepoint, false, ne));
crate::rust_method::rust_method!(nat_rust_string_each_grapheme_cluster, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Grapheme, false, ne));
crate::rust_method::rust_method!(nat_rust_string_grapheme_clusters, |env, s, _, _, b, ne| iterate_method(env, s, b, StringIteration::Grapheme, true, ne));
crate::rust_method::rust_method!(nat_rust_string_lstrip, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Left, false, ne));
crate::rust_method::rust_method!(nat_rust_string_lstrip_bang, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Left, true, ne));
crate::rust_method::rust_method!(nat_rust_string_rstrip, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Right, false, ne));
crate::rust_method::rust_method!(nat_rust_string_rstrip_bang, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Right, true, ne));
crate::rust_method::rust_method!(nat_rust_string_strip, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Both, false, ne));
crate::rust_method::rust_method!(nat_rust_string_strip_bang, |env, s, _, _, _, ne| trim_method(env, s, TrimSide::Both, true, ne));
crate::rust_method::rust_method!(nat_rust_string_reverse, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_reverse_string(env, string_pointer(s), false, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_reverse_bang, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_reverse_string(env, string_pointer(s), true, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_delete_prefix, |env, s, args, _, _, ne| affix_method(env, s, args.get(0), false, false, ne));
crate::rust_method::rust_method!(nat_rust_string_delete_prefix_bang, |env, s, args, _, _, ne| affix_method(env, s, args.get(0), false, true, ne));
crate::rust_method::rust_method!(nat_rust_string_delete_suffix, |env, s, args, _, _, ne| affix_method(env, s, args.get(0), true, false, ne));
crate::rust_method::rust_method!(nat_rust_string_delete_suffix_bang, |env, s, args, _, _, ne| affix_method(env, s, args.get(0), true, true, ne));
crate::rust_method::rust_method!(nat_rust_string_partition, |env, s, args, _, _, ne| {
    let caller = unsafe { crate::env::caller_environment(env) };
    string_outcome(|p| unsafe { nat_rust_partition_string(env, caller, string_pointer(s), args.get(0), false, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_rpartition, |env, s, args, _, _, ne| {
    let caller = unsafe { crate::env::caller_environment(env) };
    string_outcome(|p| unsafe { nat_rust_partition_string(env, caller, string_pointer(s), args.get(0), true, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_tr, |env, s, args, _, _, ne| translate_method(env, s, &args, false, false, ne));
crate::rust_method::rust_method!(nat_rust_string_tr_bang, |env, s, args, _, _, ne| translate_method(env, s, &args, false, true, ne));
crate::rust_method::rust_method!(nat_rust_string_tr_s, |env, s, args, _, _, ne| translate_method(env, s, &args, true, false, ne));
crate::rust_method::rust_method!(nat_rust_string_tr_s_bang, |env, s, args, _, _, ne| translate_method(env, s, &args, true, true, ne));

extern "C" {
    fn nat_rust_fiber_recursion_slot() -> *mut c_void;
}

fn index_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, reverse: bool, characters: bool, ne: *mut c_void) -> RubyResult<Value> {
    let (offset, supplied) = second_argument(args);
    let caller = unsafe { crate::env::caller_environment(env) };
    string_outcome(|p| unsafe { nat_rust_index_string(env, caller, string_pointer(string), args.get(0), offset, supplied, reverse, characters, ne, p) })
}

fn compare_method(env: *mut c_void, string: Value, other: Value, operation: StringComparison, ne: *mut c_void) -> RubyResult<Value> {
    let slot = unsafe { nat_rust_fiber_recursion_slot() }.cast::<*const RecursionFrame>();
    string_outcome(|p| unsafe { nat_rust_compare_strings(env, string_pointer(string), other, operation, slot, ne, p) })
}

fn select_method(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, operation: SelectorOperation, inplace: bool, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_select_string_characters(env, string_pointer(string), args.frame(), args.len(), operation, inplace, ne, p) })
}

fn substitute_method(
    env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, block: *mut c_void, global: bool, inplace: bool, ne: *mut c_void,
) -> RubyResult<Value> {
    let (replacement, supplied) = second_argument(args);
    let caller = unsafe { crate::env::caller_environment(env) };
    string_outcome(|p| unsafe {
        nat_rust_substitute_string(env, caller, string_pointer(string), args.get(0), replacement, supplied, block, global, inplace, ne, p)
    })
}

fn lines_method(
    env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, keywords: &crate::rust_method::Keywords, block: *mut c_void, collect: bool,
    ne: *mut c_void,
) -> RubyResult<Value> {
    let (separator, supplied) = first_argument(args);
    let chomp = keywords.get(0).unwrap_or(Value::NIL);
    string_outcome(|p| unsafe { nat_rust_string_lines(env, string_pointer(string), separator, supplied, chomp, block, collect, ne, p) })
}

crate::rust_method::rust_method!(nat_rust_string_dump, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_quote_string(env, string_pointer(s), true, ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_index, |env, s, args, _, _, ne| index_method(env, s, &args, false, true, ne));
crate::rust_method::rust_method!(nat_rust_string_rindex, |env, s, args, _, _, ne| index_method(env, s, &args, true, true, ne));
crate::rust_method::rust_method!(nat_rust_string_byteindex, |env, s, args, _, _, ne| index_method(env, s, &args, false, false, ne));
crate::rust_method::rust_method!(nat_rust_string_byterindex, |env, s, args, _, _, ne| index_method(env, s, &args, true, false, ne));
crate::rust_method::rust_method!(nat_rust_string_cmp, |env, s, args, _, _, ne| compare_method(env, s, args.get(0), StringComparison::Order, ne));
crate::rust_method::rust_method!(nat_rust_string_eq, |env, s, args, _, _, ne| {
    compare_method(env, s, args.get(0), StringComparison::Equal, ne).map(|value| Value::from_bool(value.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_string_eql_method, |_, s, args, _, _, _| Ok(Value::from_bool(unsafe { nat_rust_string_eql(string_pointer(s), args.get(0)) })));
crate::rust_method::rust_method!(nat_rust_string_casecmp, |env, s, args, _, _, ne| compare_method(env, s, args.get(0), StringComparison::AsciiCase, ne));
crate::rust_method::rust_method!(nat_rust_string_casecmp_p, |env, s, args, _, _, ne| compare_method(env, s, args.get(0), StringComparison::FoldCase, ne));
crate::rust_method::rust_method!(nat_rust_string_concat, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_concat_strings(env, string_pointer(s), args.frame(), args.len(), false, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_prepend, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_concat_strings(env, string_pointer(s), args.frame(), args.len(), true, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_count, |env, s, args, _, _, ne| select_method(env, s, &args, SelectorOperation::Count, false, ne));
crate::rust_method::rust_method!(nat_rust_string_delete, |env, s, args, _, _, ne| select_method(env, s, &args, SelectorOperation::Delete, false, ne));
crate::rust_method::rust_method!(nat_rust_string_delete_bang, |env, s, args, _, _, ne| select_method(env, s, &args, SelectorOperation::Delete, true, ne));
crate::rust_method::rust_method!(nat_rust_string_squeeze, |env, s, args, _, _, ne| select_method(env, s, &args, SelectorOperation::Squeeze, false, ne));
crate::rust_method::rust_method!(nat_rust_string_squeeze_bang, |env, s, args, _, _, ne| select_method(env, s, &args, SelectorOperation::Squeeze, true, ne));
crate::rust_method::rust_method!(nat_rust_string_scrub, |env, s, args, _, block, ne| {
    let (replacement, _) = first_argument(&args);
    string_outcome(|p| unsafe { nat_rust_scrub_string(env, string_pointer(s), replacement, block, false, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_sub, |env, s, args, _, block, ne| substitute_method(env, s, &args, block, false, false, ne));
crate::rust_method::rust_method!(nat_rust_string_sub_bang, |env, s, args, _, block, ne| substitute_method(env, s, &args, block, false, true, ne));
crate::rust_method::rust_method!(nat_rust_string_gsub, |env, s, args, _, block, ne| substitute_method(env, s, &args, block, true, false, ne));
crate::rust_method::rust_method!(nat_rust_string_gsub_bang, |env, s, args, _, block, ne| substitute_method(env, s, &args, block, true, true, ne));
crate::rust_method::rust_method!(nat_rust_string_lines_method, |env, s, args, keywords, block, ne| lines_method(env, s, &args, &keywords, block, true, ne));
crate::rust_method::rust_method!(nat_rust_string_each_line, |env, s, args, keywords, block, ne| lines_method(env, s, &args, &keywords, block, false, ne));

fn affix_check(env: *mut c_void, string: Value, args: &crate::rust_method::MethodArgs, suffix: bool, ne: *mut c_void) -> RubyResult<Value> {
    let caller = unsafe { crate::env::caller_environment(env) };
    let result = string_outcome(|p| unsafe { nat_rust_has_string_affix(env, caller, string_pointer(string), args.frame(), args.len(), suffix, ne, p) })?;
    Ok(Value::from_bool(result.is_truthy()))
}

crate::rust_method::rust_method!(nat_rust_string_mul, |env, s, args, _, _, ne| string_outcome(|p| unsafe { nat_rust_repeat_string(env, string_pointer(s), args.get(0), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_add, |env, s, args, _, _, ne| string_outcome(|p| unsafe { nat_rust_add_strings(env, string_pointer(s), args.get(0), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_append_as_bytes, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_append_as_bytes(env, string_pointer(s), args.frame(), args.len(), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_byteslice_method, |env, s, args, _, _, ne| {
    let (count, has_count) = second_argument(&args);
    string_outcome(|p| unsafe { nat_rust_string_byteslice(env, string_pointer(s), args.get(0), count, has_count, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_bytesplice_method, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_string_bytesplice(env, string_pointer(s), args.frame(), args.len(), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_chr, |_, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_first_string_character(string_pointer(s), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_getbyte_method, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_string_getbyte(env, string_pointer(s), args.get(0), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_include_p, |env, s, args, _, _, ne| {
    let result = string_outcome(|p| unsafe { nat_rust_string_includes(env, string_pointer(s), args.get(0), ne, p) })?;
    Ok(Value::from_bool(result.is_truthy()))
});
crate::rust_method::rust_method!(nat_rust_string_insert_method, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_string_insert(env, string_pointer(s), args.get(0), args.get(1), ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_ord_method, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_string_ord(env, string_pointer(s), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_scan, |env, s, args, _, block, ne| {
    let caller = unsafe { crate::env::caller_environment(env) };
    string_outcome(|p| unsafe { nat_rust_scan_string(env, caller, string_pointer(s), args.get(0), block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_split, |env, s, args, _, block, ne| {
    let (separator, _) = first_argument(&args);
    let (limit, has_limit) = second_argument(&args);
    string_outcome(|p| unsafe { nat_rust_split_string(env, string_pointer(s), separator, limit, has_limit, block, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_start_with_p, |env, s, args, _, _, ne| affix_check(env, s, &args, false, ne));
crate::rust_method::rust_method!(nat_rust_string_end_with_p, |env, s, args, _, _, ne| affix_check(env, s, &args, true, ne));
crate::rust_method::rust_method!(nat_rust_string_undump, |env, s, _, _, _, ne| string_outcome(|p| unsafe { nat_rust_undump_string(env, string_pointer(s), ne, p) }));
crate::rust_method::rust_method!(nat_rust_string_ascii_only_p, |_, s, _, _, _, _| Ok(Value::from_bool(unsafe { nat_rust_string_ascii_only(string_pointer(s)) })));

extern "C" {
}

fn byte_length(string: Value) -> usize {
    unsafe { crate::string_object::string_length_at(string_pointer(string)) }
}

fn unpack_method(env: *mut c_void, string: Value, format: Value, offset: Option<Value>, single: bool, ne: *mut c_void) -> RubyResult<Value> {
    let directives = crate::value::coerce_value(env, format, crate::value::ValueConversion::String, ne)?;
    let size = byte_length(string);
    let mut start = 0usize;
    if let Some(offset) = offset {
        let offset = crate::value::coerce_value(env, offset, crate::value::ValueConversion::Integer, ne)?;
        let negative = crate::send_with_arguments(env, offset, c"negative?", &[], ne)?.is_truthy();
        if negative {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"offset can't be negative", ne);
        }
        let beyond = crate::send_with_arguments(env, offset, c">", &[Value::from_fixnum(size as i64)], ne)?.is_truthy();
        if beyond {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"offset outside of string", ne);
        }
        start = offset.as_fixnum().unwrap_or(0) as usize;
        if start == size {
            if single {
                return Ok(Value::NIL);
            }
            let (handle, result) = crate::array_object::ArrayHandle::create(1, ne)?;
            let _lock = crate::gc::GcLock::new();
            unsafe { handle.push_locked(Value::NIL) };
            return Ok(result);
        }
    }
    string_outcome(|p| unsafe { crate::string_unpacker::nat_rust_string_unpack(env, string_pointer(string), string_pointer(directives), start, single, ne, p) })
}

crate::rust_method::rust_method!(nat_rust_string_ltlt, |env, s, args, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_concat_strings(env, string_pointer(s), args.frame(), 1, false, ne, p) })?;
    Ok(s)
});
crate::rust_method::rust_method!(nat_rust_string_bytesize, |_, s, _, _, _, _| Ok(Value::from_fixnum(byte_length(s) as i64)));
crate::rust_method::rust_method!(nat_rust_string_empty_p, |_, s, _, _, _, _| Ok(Value::from_bool(byte_length(s) == 0)));
crate::rust_method::rust_method!(nat_rust_string_encoding_method, |env, s, _, _, _, _| {
    Ok(Value::from_bits(crate::encoding::nat_rust_value_encoding(env, s) as u64))
});
crate::rust_method::rust_method!(nat_rust_string_length_method, |_, s, _, _, _, _| {
    Ok(Value::from_fixnum(unsafe { nat_rust_string_character_count(string_pointer(s)) } as i64))
});
crate::rust_method::rust_method!(nat_rust_string_intern, |env, s, _, _, _, ne| {
    let encoding = crate::encoding::nat_rust_value_encoding(env, s);
    let _lock = crate::gc::GcLock::new();
    string_outcome(|p| unsafe { crate::symbol_object::nat_rust_intern_symbol(crate::string_object::string_bytes_address(string_pointer(s)), byte_length(s), encoding, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_to_s, |env, s, _, _, _, ne| {
    let string_class = crate::top_level_constant(env, c"String", ne)?;
    if crate::object::real_class(s).to_bits() == string_class.to_bits() {
        return Ok(s);
    }
    let encoding = crate::encoding::nat_rust_value_encoding(env, s);
    string_from_bytes(unsafe { crate::string_object::string_bytes_address(string_pointer(s)) }, byte_length(s), encoding, ne)
});
crate::rust_method::rust_method!(nat_rust_string_unpack_method, |env, s, args, keywords, _, ne| unpack_method(env, s, args.get(0), keywords.get(0), false, ne));
crate::rust_method::rust_method!(nat_rust_string_unpack1, |env, s, args, keywords, _, ne| unpack_method(env, s, args.get(0), keywords.get(0), true, ne));
crate::rust_method::rust_method!(nat_rust_string_valid_encoding_p, |_, s, _, _, _, _| {
    Ok(Value::from_bool(unsafe { nat_rust_string_encoding_validity(string_pointer(s), nat_rust_string_validity_cache(s)) }))
});

crate::rust_method::rust_method!(nat_rust_string_inspect_method, |env, s, _, _, _, ne| {
    string_outcome(|p| unsafe { nat_rust_quote_string(env, string_pointer(s), false, ne, p) })
});
crate::rust_method::rust_method!(nat_rust_string_initialize_method, |env, s, args, keywords, _, ne| {
    let has_source = args.len() == 1;
    let source = if has_source { args.get(0) } else { Value::NIL };
    let encoding = keywords.get(0).unwrap_or(Value::NIL);
    let capacity = keywords.get(1).unwrap_or(Value::NIL);
    string_outcome(|p| unsafe { nat_rust_initialize_string(env, string_pointer(s), source, has_source, encoding, capacity, ne, p) })
});

extern "C" {
    fn nat_rust_env_errno(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status;
    fn crypt(key: *const core::ffi::c_char, salt: *const core::ffi::c_char) -> *mut core::ffi::c_char;
    fn strlen(text: *const core::ffi::c_char) -> usize;
}

fn replace_contents(env: *mut c_void, string: Value, result: Value, ne: *mut c_void) -> RubyResult<Value> {
    string_outcome(|p| unsafe { nat_rust_replace_string_contents(env, string_pointer(string), string_pointer(result), ne, p) })
}

crate::rust_method::rust_method!(nat_rust_string_succ, |_, s, _, _, _, ne| string_successor(string_pointer(s), ne));
crate::rust_method::rust_method!(nat_rust_string_succ_bang, |env, s, _, _, _, ne| {
    crate::assert_not_frozen(env, s, ne)?;
    let next = string_successor(string_pointer(s), ne)?;
    replace_contents(env, s, next, ne)
});
crate::rust_method::rust_method!(nat_rust_string_scrub_bang, |env, s, args, _, block, ne| {
    let replacement = if args.len() > 0 { args.get(0) } else { Value::NIL };
    let result = string_outcome(|p| unsafe { nat_rust_scrub_string(env, string_pointer(s), replacement, block, true, ne, p) })?;
    if !result.is_nil() {
        replace_contents(env, s, result, ne)?;
    }
    Ok(s)
});
crate::rust_method::rust_method!(nat_rust_string_setbyte_method, |env, s, args, _, _, ne| {
    let (mut offset, mut byte, mut apply) = (0usize, 0u8, false);
    let result = string_outcome(|p| unsafe {
        nat_rust_string_setbyte(env, string_pointer(s), args.get(0), args.get(1), &mut offset, &mut byte, &mut apply, ne, p)
    })?;
    if apply {
        unsafe { nat_rust_string_store_byte(string_pointer(s), offset, byte) };
    }
    Ok(result)
});
crate::rust_method::rust_method!(nat_rust_string_crypt, |env, s, args, _, _, ne| {
    let bytes = unsafe { crate::string_object::string_bytes_address(string_pointer(s)) };
    let length = byte_length(s);
    let mut index = 0;
    while index < length {
        if unsafe { bytes.add(index).read() } == 0 {
            return crate::integer_methods::integer_error(env, c"ArgumentError", c"string contains null byte", ne);
        }
        index = index.wrapping_add(1);
    }
    let salt = crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::String, ne)?;
    let salt_bytes = unsafe { crate::string_object::string_bytes_address(string_pointer(salt)) }.cast::<core::ffi::c_char>();
    if unsafe { strlen(salt_bytes) } < 2 {
        return crate::integer_methods::integer_error(env, c"ArgumentError", c"salt too short (need >=2 bytes)", ne);
    }
    let crypted = unsafe { crypt(bytes.cast(), salt_bytes) };
    if crypted.is_null() {
        return string_outcome(|p| unsafe { nat_rust_env_errno(env, ne, p) });
    }
    string_from_bytes(crypted.cast(), unsafe { strlen(crypted) }, unsafe { nat_rust_undump_utf8_encoding() }, ne)
});

crate::rust_call::rust_call!(nat_rust_cgi_to_str, |env, _, args, ne| {
    crate::value::coerce_value(env, args.get(0), crate::value::ValueConversion::StringLiteralError, ne)
});

unsafe fn interpolation_to_s(env: *mut c_void, part: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, part, c"to_s", &[], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn reverse_string_match(env: *mut c_void, pattern: Value, subject: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, pattern, c"=~", &[subject], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn string_send_regexp_match(env: *mut c_void, pattern: Value, string: Value, position: Value, supplied: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if supplied {
        crate::send_with_arguments(env, pattern, c"match", &[string, position], native_exception)
    } else {
        crate::send_with_arguments(env, pattern, c"match", &[string], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn string_upto_successor(env: *mut c_void, current: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, Value::from_bits(current as u64), c"succ", &[], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

// object_layout.cpp checks these offsets: StringObject's TM::String starts at
// 48, holding the byte pointer and then the length.
const STRING_STORAGE_OFFSET: usize = 48;

/// The bytes of a String, which stay valid until the string changes.
///
/// # Safety
///
/// `string` must be a live StringObject.
pub(crate) unsafe fn string_bytes_address(string: *mut c_void) -> *const u8 {
    let bytes = unsafe { *(string.cast::<u8>().wrapping_add(STRING_STORAGE_OFFSET) as *const *const u8) };
    if bytes.is_null() { b"".as_ptr() } else { bytes }
}

/// The length of a String in bytes.
///
/// # Safety
///
/// `string` must be a live StringObject.
pub(crate) unsafe fn string_length_at(string: *mut c_void) -> usize {
    unsafe { *(string.cast::<u8>().wrapping_add(STRING_STORAGE_OFFSET + 8) as *const usize) }
}

// object_layout.cpp checks this offset.
pub(crate) unsafe fn string_encoding(string: *mut c_void) -> *mut c_void {
    unsafe { *((string as *const u8).wrapping_add(72) as *const *mut c_void) }
}

pub(crate) unsafe fn encoding_number(encoding: *const core::ffi::c_void) -> usize {
    unsafe { *((encoding as *const u8).wrapping_add(crate::encoding::ENCODING_NUMBER_OFFSET) as *const usize) }
}

// A String is an object header followed by this data. Rust lays the object
// out itself; string_object.hpp mirrors it for the C++ handle class. The
// bytes are a TM::String, whose buffer comes from malloc.
#[repr(C)]
struct StringData {
    buffer: crate::string_buffer::StringBuffer,
    encoding: *mut c_void,
    chilled: u32,
    validity: u32,
    // The Strings that pack("p"/"P") took addresses of, kept alive for
    // unpack; null when there are none.
    associated: *mut c_void,
}

const STRING_DATA_OFFSET: usize = 48;
const STRING_SIZE: usize = STRING_DATA_OFFSET + core::mem::size_of::<StringData>();

/// The data of a String, for the C++ handle class.
#[no_mangle]
extern "C" fn nat_rust_string_data(string: *const c_void) -> *mut c_void {
    string.cast::<u8>().wrapping_add(STRING_DATA_OFFSET).cast_mut().cast()
}

/// An empty String of class `klass` in `encoding`.
///
/// # Safety
///
/// `klass` and `encoding` must be live and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_allocate_string(klass: Value, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::object::allocate_object(klass.to_bits() as *mut c_void, crate::object::STRING, STRING_SIZE, native_exception).map(|cell| {
        let data = nat_rust_string_data(cell.cast()).cast::<StringData>();
        let buffer = crate::string_buffer::StringBuffer { bytes: core::ptr::null_mut(), length: 0, capacity: 0 };
        unsafe { data.write(StringData { buffer, encoding, chilled: 0, validity: 0, associated: core::ptr::null_mut() }) };
        Value::from_bits(cell as u64)
    });
    unsafe { write_value_outcome(outcome, payload) }
}

/// A copy of a String for dup and clone.
///
/// # Safety
///
/// `source` is a live String and the outcome slots writable.
pub(crate) unsafe extern "C" fn copy_string(_env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let _lock = crate::gc::GcLock::new();
    let klass = Value::from_bits(unsafe { crate::object::nat_rust_value_class(source) } as u64);
    let original = unsafe { &*string_data(source.to_bits() as *mut c_void) };
    let outcome = allocate_string(klass, original.encoding, native_exception).map(|copy| {
        unsafe { crate::object::nat_rust_copy_object_header(copy.to_bits() as *mut c_void, source.to_bits() as *const c_void) };
        let data = unsafe { &mut *string_data(copy.to_bits() as *mut c_void) };
        data.validity = original.validity;
        data.associated = original.associated;
        data.buffer.set(original.buffer.bytes, original.buffer.length);
        copy
    });
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) fn allocate_string(klass: Value, encoding: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut detail = 0;
    let status = unsafe { nat_rust_allocate_string(klass, encoding, native_exception, &mut detail) };
    read_value_outcome(status, detail)
}

/// String.allocate: an empty binary String.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_string(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { nat_rust_allocate_string(klass, nat_rust_binary_encoding(), native_exception, payload) }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let data = unsafe { &*nat_rust_string_data(object).cast::<StringData>() };
    let status = unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.encoding as u64), native_exception, payload) };
    if !matches!(status, Status::Ok) || data.associated.is_null() {
        return status;
    }
    unsafe { crate::nat_rust_visit_value(visitor, Value::from_bits(data.associated as u64), native_exception, payload) }
}

// Marks a String from Symbol#to_s, which warns before its first mutation.
pub(crate) fn chilled_by_symbol(string: Value) -> bool {
    unsafe { (*string_data(string.to_bits() as *mut c_void)).chilled == 2 }
}

pub(crate) fn copy_chilled(source: Value, copy: Value) {
    let chilled = unsafe { (*string_data(source.to_bits() as *mut c_void)).chilled };
    if chilled != 0 {
        unsafe { (*string_data(copy.to_bits() as *mut c_void)).chilled = chilled };
    }
}

pub(crate) fn unset_chilled(string: Value) {
    unsafe { (*string_data(string.to_bits() as *mut c_void)).chilled = 0 };
}

pub(crate) fn set_chilled_by_symbol(string: Value) {
    unsafe { (*string_data(string.to_bits() as *mut c_void)).chilled = 2 };
}

pub(crate) fn copy_associated(source: Value, copy: Value) {
    let associated = unsafe { (*string_data(source.to_bits() as *mut c_void)).associated };
    unsafe { (*string_data(copy.to_bits() as *mut c_void)).associated = associated };
}

pub(crate) fn set_associated(string: *mut c_void, associates: Value) {
    unsafe { (*string_data(string)).associated = if associates.is_nil() { core::ptr::null_mut() } else { associates.to_bits() as *mut c_void } };
}

// unpack("p"/"P"): the String packed at `pointer`, found among the ones the
// source's pack associated with it.
pub(crate) unsafe fn nat_rust_unpack_pointer(
    env: *mut c_void, source: *mut c_void, pointer: usize, length: i32, limited: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::errors::{raise, Part};
    let outcome = (|| {
        if pointer == 0 {
            return Ok(Value::NIL);
        }
        let associates = unsafe { (*string_data(source)).associated };
        if associates.is_null() {
            return raise(env, c"ArgumentError", &[Part::Text(b"no associated pointer")], native_exception);
        }
        let Some(array) = crate::array_object::ArrayHandle::from_value(Value::from_bits(associates as u64)) else {
            return raise(env, c"ArgumentError", &[Part::Text(b"no associated pointer")], native_exception);
        };
        let mut index = 0;
        while let Some(value) = array.get(index) {
            index = index.wrapping_add(1);
            if !unsafe { crate::object::is_string(value) } {
                continue;
            }
            let string = value.to_bits() as *mut c_void;
            if unsafe { string_bytes_address(string) } as usize != pointer {
                continue;
            }
            let wanted = length as usize;
            if limited && wanted < unsafe { string_length_at(string) } {
                return string_from_bytes(pointer as *const u8, wanted, unsafe { nat_rust_binary_encoding() }, native_exception);
            }
            return Ok(value);
        }
        raise(env, c"ArgumentError", &[Part::Text(b"non associated pointer")], native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_string_byte_at(string: *mut c_void, offset: usize) -> c_int {
    let buffer = unsafe { &(*string_data(string)).buffer };
    if offset < buffer.length { c_int::from(unsafe { buffer.bytes.wrapping_add(offset).read() }) } else { -1 }
}

pub(crate) unsafe fn nat_rust_truncate_string(string: *mut c_void, length: usize) {
    truncate_bytes(string, length);
}

pub(crate) unsafe fn nat_rust_set_string_encoding(string: *mut c_void, encoding: *mut c_void) {
    set_encoding(string, encoding);
}

unsafe fn nat_rust_finish_undump(result: *mut c_void, length: usize, encoding: *mut c_void) {
    truncate_bytes(result, length);
    set_encoding(result, encoding);
}

pub(crate) unsafe fn nat_rust_append_string_bytes(output: *mut c_void, bytes: *const u8, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(append_bytes(output, bytes, length, native_exception).map(|_| 0), payload) }
}

unsafe fn nat_rust_append_string_span(output: *mut c_void, input: *mut c_void, start: usize, length: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let bytes = unsafe { string_bytes_address(input) }.wrapping_add(start);
    unsafe { write_outcome(append_bytes(output, bytes, length, native_exception).map(|_| 0), payload) }
}

// A new String of `size` zero bytes in `encoding`; `bytes` receives its
// buffer for the caller to fill.
unsafe fn nat_rust_allocate_sized_string(size: usize, encoding: *mut c_void, bytes: *mut *mut u8, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let class = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::String) };
        let mut detail = 0;
        let status = unsafe { nat_rust_allocate_string(Value::from_bits(class as u64), encoding, native_exception, &mut detail) };
        let string = read_value_outcome(status, detail)?;
        let pointer = string.to_bits() as *mut c_void;
        let buffer = unsafe { &mut (*string_data(pointer)).buffer };
        if !buffer.reserve(size) {
            return out_of_memory(native_exception);
        }
        unsafe { zero_bytes(buffer.bytes, size.wrapping_add(1)) };
        buffer.length = size;
        unsafe { bytes.write(buffer.bytes) };
        Ok(string)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Replaces the bytes of `string` with `size` bytes that `write` fills into a
// buffer of at least `capacity`, and sets its encoding.
unsafe fn nat_rust_write_string_buffer(
    string: *mut c_void, encoding: *mut c_void, size: usize, capacity: usize, context: *const c_void,
    write: unsafe extern "C" fn(*const c_void, *mut u8), native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut buffer = crate::string_buffer::StringBuffer { bytes: core::ptr::null_mut(), length: 0, capacity: 0 };
        if !buffer.reserve(if capacity > size { capacity } else { size }) {
            return out_of_memory(native_exception);
        }
        unsafe {
            zero_bytes(buffer.bytes, size.wrapping_add(1));
            write(context, buffer.bytes);
            buffer.bytes.wrapping_add(size).write(0);
        }
        buffer.length = size;
        let previous = {
            let _lock = crate::gc::GcLock::new();
            core::mem::replace(unsafe { &mut (*string_data(string)).buffer }, buffer)
        };
        extern "C" {
            fn free(pointer: *mut c_void);
        }
        unsafe { free(previous.bytes.cast()) };
        set_encoding(string, encoding);
        Ok(Value::from_bits(string as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn zero_bytes(bytes: *mut u8, length: usize) {
    extern "C" {
        fn memset(destination: *mut c_void, value: c_int, len: usize) -> *mut c_void;
    }
    unsafe { memset(bytes.cast(), 0, length) };
}

// The separator for chomp: the argument when given, else `$/`, converted
// with to_str; nil means no separator.
unsafe fn nat_rust_chomp_separator(env: *mut c_void, argument: Value, supplied: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let separator = if supplied { argument } else { crate::read_global(env, c"$/", native_exception)? };
        if separator.is_nil() {
            return Ok(Value::NIL);
        }
        coerce_value(env, separator, ValueConversion::String, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_append_translated_codepoint(output: *mut c_void, codepoint: u64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut bytes = [0u8; 4];
    let encoding = unsafe { encoding_number(string_encoding(output)) };
    let length = unsafe { crate::encoding::nat_rust_encoding_encode(encoding, codepoint as i64, bytes.as_mut_ptr()) };
    unsafe { write_outcome(append_bytes(output, bytes.as_ptr(), length, native_exception).map(|_| 0), payload) }
}

unsafe fn nat_rust_quote_encoding_name(encoding: *mut c_void, length: *mut usize) -> *const u8 {
    extern "C" {
        fn strlen(text: *const core::ffi::c_char) -> usize;
    }
    let name = crate::encoding::nat_rust_encoding_name_at(unsafe { encoding_number(encoding) }, 0);
    unsafe { length.write(strlen(name)) };
    name.cast()
}

// Keep these bits in sync with their uses in quote_string.
unsafe fn nat_rust_quote_encoding_flags(encoding: *mut c_void) -> u8 {
    let number = unsafe { encoding_number(encoding) };
    let mut flags = u8::from(crate::encoding::is_ascii_compatible(number)) | (u8::from(crate::encoding::is_dummy(number)) << 1);
    match number {
        crate::encoding::UTF_8 => flags |= 4 | 8,
        crate::encoding::UTF_16LE | crate::encoding::UTF_16BE | crate::encoding::UTF_32LE | crate::encoding::UTF_32BE => flags |= 4,
        _ => {}
    }
    flags
}

fn string_is_valid(string: *mut c_void) -> bool {
    unsafe { nat_rust_string_encoding_validity(string, (&raw mut (*string_data(string)).validity).cast()) }
}

pub(crate) unsafe fn nat_rust_encoding_name_of(encoding: *mut c_void) -> *const core::ffi::c_char {
    encoding_name(encoding)
}

fn encoding_name(encoding: *mut c_void) -> *const core::ffi::c_char {
    crate::encoding::nat_rust_encoding_name_at(unsafe { encoding_number(encoding) }, 0)
}

fn invalid_byte_sequence<T>(env: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"ArgumentError", &[Part::Text(b"invalid byte sequence in "), Part::CPointer(encoding_name(encoding))], native_exception)
}

fn incompatible_encodings<T>(env: *mut c_void, first: *mut c_void, second: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(
        env, c"Encoding::CompatibilityError",
        &[Part::Text(b"incompatible character encodings: "), Part::CPointer(encoding_name(first)), Part::Text(b" and "), Part::CPointer(encoding_name(second))],
        native_exception,
    )
}

/// # Safety
///
/// `string` must be a live String.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_check_string_encoding_validity(string: *const c_void) -> bool {
    let string = string.cast_mut();
    unsafe { crate::encoding::nat_rust_encoding_valid_string(encoding_number(string_encoding(string)), string_bytes_address(string), string_length_at(string)) }
}

/// # Safety
///
/// `string` must be a live String.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_string_valid_encoding(string: *mut c_void) -> bool {
    string_is_valid(string)
}

/// Raises ArgumentError unless the String is valid in its encoding.
///
/// # Safety
///
/// `string` must be a live String and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_check_string_encoding(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if string_is_valid(string) { Ok(0) } else { invalid_byte_sequence(env, unsafe { string_encoding(string) }, native_exception) };
    unsafe { write_outcome(outcome, payload) }
}

/// # Safety
///
/// Both Strings must be live.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_strings_are_compatible(left: *mut c_void, right: *mut c_void) -> bool {
    !unsafe { crate::encoding::nat_rust_compatible_string_encodings(left, right) }.is_null()
}

/// The encoding two Strings combine into, raising when there's none.
///
/// # Safety
///
/// Both Strings must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_compatible_string_encoding(env: *mut c_void, string: *mut c_void, other: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let encoding = unsafe { crate::encoding::nat_rust_compatible_string_encodings(string, other) };
    let outcome = if encoding.is_null() {
        incompatible_encodings(env, unsafe { string_encoding(string) }, unsafe { string_encoding(other) }, native_exception)
    } else {
        Ok(encoding as u64)
    };
    unsafe { write_outcome(outcome, payload) }
}

/// Checks that an affix can combine with the String, and returns whether it
/// is valid in its encoding when `require_valid` is set (true otherwise).
///
/// # Safety
///
/// Both Strings must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_validate_string_affix(
    env: *mut c_void, string: *mut c_void, affix: *mut c_void, require_valid: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = if unsafe { nat_rust_strings_are_compatible(string, affix) } {
        Ok(Value::from_bool(!require_valid || string_is_valid(affix)))
    } else {
        incompatible_encodings(env, unsafe { string_encoding(string) }, unsafe { string_encoding(affix) }, native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// Both Strings must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_append_compatible_string(
    receiver: *mut c_void, operand: *mut c_void, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = append_bytes(receiver, unsafe { string_bytes_address(operand) }, unsafe { string_length_at(operand) }, native_exception).map(|_| {
        set_encoding(receiver, encoding);
        0
    });
    unsafe { write_outcome(outcome, payload) }
}

/// Replaces the receiver's contents and encoding with the result's.
///
/// # Safety
///
/// Both Strings must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_replace_string_contents(
    env: *mut c_void, receiver: *mut c_void, result: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        crate::assert_not_frozen(env, Value::from_bits(receiver as u64), native_exception)?;
        set_bytes(receiver, unsafe { string_bytes_address(result) }, unsafe { string_length_at(result) }, native_exception)?;
        set_encoding(receiver, unsafe { string_encoding(result) });
        Ok(Value::from_bits(receiver as u64))
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// Whether the value answers `<=>` (when `order`) or `to_str`.
///
/// # Safety
///
/// The environment must be live and the outcome slots writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_check_string_comparison_method(env: *mut c_void, argument: Value, order: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::responds_to(env, argument, if order { c"<=>" } else { c"to_str" }, native_exception).map(Value::from_bool);
    unsafe { write_value_outcome(outcome, payload) }
}

// Converts with to_int and checks that the result fits a C int.
fn int_argument(env: *mut c_void, value: Value, native_exception: *mut c_void) -> RubyResult<i64> {
    use crate::errors::{raise, Part};
    let number = crate::integer_methods::integer_to_i64(env, value, native_exception)?;
    if number < i64::from(c_int::MIN) {
        return raise(env, c"RangeError", &[Part::Text(b"integer "), Part::Integer(number), Part::Text(b" too small to convert to 'int'")], native_exception);
    }
    if number > i64::from(c_int::MAX) {
        return raise(env, c"RangeError", &[Part::Text(b"integer "), Part::Integer(number), Part::Text(b" too big to convert to 'int'")], native_exception);
    }
    Ok(number)
}

unsafe fn nat_rust_coerce_string_byte(env: *mut c_void, argument: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let integer = coerce_value(env, argument, ValueConversion::Integer, native_exception)?;
        let byte = match integer.as_fixnum() {
            Some(number) => number & 255,
            None => crate::send_with_arguments(env, integer, c"&", &[Value::from_fixnum(255)], native_exception)?.as_fixnum().unwrap_or(0),
        };
        Ok(byte as u64)
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_string_integer_int(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(int_argument(env, value, native_exception).map(|number| number as u64), payload) }
}

unsafe fn nat_rust_split_limit(env: *mut c_void, limit: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(int_argument(env, limit, native_exception).map(|number| number as u64), payload) }
}

unsafe fn nat_rust_coerce_string_index(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(crate::integer_methods::integer_to_i64(env, value, native_exception).map(|number| number as u64), payload) }
}

unsafe fn nat_rust_string_byteslice_range(value: Value, range: *mut ByteSliceRange) -> bool {
    let Some((begin, end, exclude_end)) = crate::range_object::range_endpoints(value) else {
        return false;
    };
    unsafe { range.write(ByteSliceRange { begin, end, exclude_end }) };
    true
}

unsafe fn nat_rust_bytesplice_boundary(string: *mut c_void, offset: usize) -> bool {
    let length = unsafe { string_length_at(string) };
    if offset == length {
        return true;
    }
    let (mut index, mut size) = (offset, 0);
    unsafe { crate::encoding::nat_rust_encoding_next_char(encoding_number(string_encoding(string)), string_bytes_address(string), length, &mut index, &mut size) }
}

// The default separator for split: `$;`, with a warning when it's set.
unsafe fn nat_rust_split_default(env: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn nat_rust_env_warn_message(env: *mut c_void, message: Value, native_exception: *mut c_void, payload: *mut u64) -> Status;
    }
    let outcome = (|| {
        let separator = crate::read_global(env, c"$;", native_exception)?;
        if !separator.is_nil() {
            let message = crate::format_start(c"$; is set to non-nil value", native_exception)?;
            let mut detail = 0;
            let status = unsafe { nat_rust_env_warn_message(env, message, native_exception, &mut detail) };
            read_outcome(status, detail)?;
        }
        Ok(separator)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_split_separator(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = try_convert_string(env, value, native_exception).and_then(|separator| {
        if separator.is_nil() {
            return raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(value), Part::Text(b" (expected Regexp)")], native_exception);
        }
        Ok(separator)
    });
    unsafe { write_value_outcome(outcome, payload) }
}

// Whether the next character is whitespace for split, advancing past it.
unsafe fn nat_rust_split_space(string: *mut c_void, offset: *mut usize) -> bool {
    let start = unsafe { offset.read() };
    let encoding = unsafe { encoding_number(string_encoding(string)) };
    let bytes = unsafe { string_bytes_address(string) };
    let mut size = 0;
    unsafe { crate::encoding::nat_rust_encoding_next_char(encoding, bytes, string_length_at(string), offset, &mut size) };
    if size == 0 {
        return false;
    }
    let codepoint = unsafe { crate::encoding::nat_rust_encoding_decode(encoding, bytes.wrapping_add(start), size) };
    matches!(codepoint, 0x20 | 0x09 | 0x0a | 0x0d | 0x0b | 0x0c)
}

unsafe fn nat_rust_line_break_character(encoding: *mut c_void, carriage_return: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut bytes = [0u8; 4];
    let codepoint = if carriage_return { 0x0d } else { 0x0a };
    let length = unsafe { crate::encoding::nat_rust_encoding_encode(encoding_number(encoding), codepoint, bytes.as_mut_ptr()) };
    unsafe { write_value_outcome(string_from_bytes(bytes.as_ptr(), length, encoding, native_exception), payload) }
}

unsafe fn nat_rust_string_validity_cache(string: Value) -> *mut c_int {
    unsafe { (&raw mut (*string_data(string.to_bits() as *mut c_void)).validity).cast() }
}

unsafe fn nat_rust_string_store_byte(string: *mut c_void, offset: usize, byte: u8) {
    unsafe { (*string_data(string)).buffer.bytes.wrapping_add(offset).write(byte) };
    forget_validity(string);
}

fn encoding_error<T>(env: *mut c_void, text: &[u8], encoding: *mut c_void, native_exception: *mut c_void) -> RubyResult<T> {
    use crate::errors::{raise, Part};
    raise(env, c"Encoding::CompatibilityError", &[Part::Text(text), Part::CPointer(encoding_name(encoding))], native_exception)
}

fn require_ascii_compatible(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void) -> RubyResult<u64> {
    let encoding = unsafe { string_encoding(string) };
    if crate::encoding::is_ascii_compatible(unsafe { encoding_number(encoding) }) {
        return Ok(0);
    }
    encoding_error(env, b"ASCII incompatible encoding: ", encoding, native_exception)
}

unsafe fn nat_rust_require_ascii_numeric_encoding(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(require_ascii_compatible(env, string, native_exception), payload) }
}

unsafe fn nat_rust_undump_incompatible_encoding(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_outcome(require_ascii_compatible(env, string, native_exception), payload) }
}

unsafe fn nat_rust_box_string_float(text: *const u8, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn strtod(text: *const core::ffi::c_char, end: *mut *mut core::ffi::c_char) -> f64;
    }
    let number = unsafe { strtod(text.cast(), core::ptr::null_mut()) };
    unsafe { write_value_outcome(crate::float_object::box_float(number, native_exception), payload) }
}

// Checks before trimming: a dummy encoding can't be trimmed, and an
// in-place trim needs a mutable receiver.
unsafe fn nat_rust_prepare_string_trim(env: *mut c_void, string: *mut c_void, check_encoding: bool, inplace: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let encoding = unsafe { string_encoding(string) };
        if check_encoding && crate::encoding::is_dummy(unsafe { encoding_number(encoding) }) {
            return encoding_error(env, b"incompatible encoding with this operation: ", encoding, native_exception);
        }
        if inplace {
            crate::assert_not_frozen(env, Value::from_bits(string as u64), native_exception)?;
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_validate_string_trim_end(env: *mut c_void, string: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = if string_is_valid(string) { Ok(0) } else { encoding_error(env, b"invalid byte sequence in ", unsafe { string_encoding(string) }, native_exception) };
    unsafe { write_outcome(outcome, payload) }
}

// The codepoint after (or before, when `reverse`) `offset`, moving past it;
// -1 at the end. Invalid bytes raise.
unsafe fn nat_rust_string_trim_codepoint(env: *mut c_void, string: *mut c_void, offset: *mut usize, reverse: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let encoding = unsafe { string_encoding(string) };
        let number = unsafe { encoding_number(encoding) };
        let bytes = unsafe { string_bytes_address(string) };
        let mut size = 0;
        let valid = if reverse {
            unsafe { crate::encoding::nat_rust_encoding_prev_char(number, bytes, offset, &mut size) }
        } else {
            unsafe { crate::encoding::nat_rust_encoding_next_char(number, bytes, string_length_at(string), offset, &mut size) }
        };
        let start = if reverse { unsafe { offset.read() } } else { unsafe { offset.read() }.wrapping_sub(size) };
        let codepoint = if valid && size != 0 { unsafe { crate::encoding::nat_rust_encoding_decode(number, bytes.wrapping_add(start), size) } } else { -1 };
        if !valid || (size != 0 && codepoint < 0) {
            if reverse {
                return encoding_error(env, b"invalid byte sequence in ", encoding, native_exception);
            }
            return invalid_byte_sequence(env, encoding, native_exception);
        }
        Ok(codepoint as u64)
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_next_selector_codepoint(env: *mut c_void, string: *mut c_void, offset: *mut usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    extern "C" {
        fn nat_rust_encoding_next_codepoint(encoding: usize, bytes: *const u8, length: usize, index: *mut usize, size: *mut c_int, codepoint: *mut i64) -> bool;
    }
    let outcome = (|| {
        let encoding = unsafe { string_encoding(string) };
        let (mut size, mut codepoint) = (0, 0);
        let valid = unsafe {
            nat_rust_encoding_next_codepoint(encoding_number(encoding), string_bytes_address(string), string_length_at(string), offset, &mut size, &mut codepoint)
        };
        if !valid {
            return invalid_byte_sequence(env, encoding, native_exception);
        }
        Ok(if size == 0 { u64::MAX } else { codepoint as u64 })
    })();
    unsafe { write_outcome(outcome, payload) }
}

unsafe fn nat_rust_invalid_selector_range(env: *mut c_void, selector: *mut c_void, first: u64, last: u64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let number = unsafe { encoding_number(string_encoding(selector)) };
    let (mut first_bytes, mut last_bytes) = ([0u8; 4], [0u8; 4]);
    let first_length = unsafe { crate::encoding::nat_rust_encoding_encode(number, first as i64, first_bytes.as_mut_ptr()) };
    let last_length = unsafe { crate::encoding::nat_rust_encoding_encode(number, last as i64, last_bytes.as_mut_ptr()) };
    let outcome: RubyResult<u64> = raise(
        env, c"ArgumentError",
        &[Part::Text(b"invalid range \""), Part::Bytes(first_bytes.as_ptr(), first_length), Part::Text(b"-"), Part::Bytes(last_bytes.as_ptr(), last_length), Part::Text(b"\" in string transliteration")],
        native_exception,
    );
    unsafe { write_outcome(outcome, payload) }
}

// The case-mapping option a Symbol names, as CaseMapType bits.
unsafe fn nat_rust_string_case_option(argument: Value) -> u8 {
    if unsafe { crate::object::nat_rust_value_type(argument) } != crate::object::SYMBOL {
        return 0;
    }
    extern "C" {
        fn nat_rust_symbol_bytes(symbol: *const c_void, length: *mut usize) -> *const u8;
    }
    let mut length = 0;
    let bytes = unsafe { nat_rust_symbol_bytes(argument.to_bits() as *const c_void, &mut length) };
    let name = unsafe { &*core::ptr::slice_from_raw_parts(bytes, length) };
    match name {
        b"ascii" => 1,
        b"turkic" => 2,
        b"lithuanian" => 4,
        b"fold" => 8,
        _ => 0,
    }
}

unsafe fn nat_rust_string_case_is_byte_encoding(encoding: *mut c_void, ascii: bool) -> bool {
    use crate::encoding::{nat_rust_encoding_property, EncodingProperty};
    let number = unsafe { encoding_number(encoding) };
    if ascii {
        return number == crate::encoding::UTF_8
            || (nat_rust_encoding_property(number, EncodingProperty::SingleByte) != 0 && crate::encoding::is_ascii_compatible(number));
    }
    number == 1 || number == 2
}

unsafe fn nat_rust_complex_polar(env: *mut c_void, magnitude: Value, angle: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::top_level_constant(env, c"Complex", native_exception)
        .and_then(|complex| crate::send_with_arguments(env, complex, c"polar", &[magnitude, angle], native_exception));
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_encode_line_separator(env: *mut c_void, separator: Value, encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, separator, c"encode", &[Value::from_bits(encoding as u64)], native_exception);
    unsafe { write_value_outcome(outcome, payload) }
}

// sub and gsub without a replacement or block: gsub returns an enumerator,
// sub needs its second argument.
unsafe fn nat_rust_substitution_without_replacement(
    env: *mut c_void, string: *mut c_void, pattern: Value, global: bool, inplace: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        if !global {
            return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"wrong number of arguments (given 1, expected 2)")], native_exception);
        }
        let method = crate::value::intern_method_name(if inplace { c"gsub!" } else { c"gsub" }, native_exception)?;
        crate::send_with_arguments(env, Value::from_bits(string as u64), c"enum_for", &[method, pattern], native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// A sub/gsub replacement: a String or Hash as is, else to_hash, else to_str.
unsafe fn nat_rust_coerce_substitution_replacement(env: *mut c_void, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = (|| {
        let kind = unsafe { crate::object::nat_rust_value_type(value) };
        if kind == crate::object::STRING || kind == crate::object::HASH {
            return Ok(value);
        }
        if crate::responds_to(env, value, c"to_hash", native_exception)? {
            let hash = crate::send_with_arguments(env, value, c"to_hash", &[], native_exception)?;
            if unsafe { crate::object::nat_rust_value_type(hash) } == crate::object::HASH {
                return Ok(hash);
            }
            if !hash.is_nil() {
                return raise(
                    env, c"TypeError",
                    &[Part::Text(b"can't convert "), Part::ClassOf(value), Part::Text(b" to Hash ("), Part::ClassOf(value), Part::Text(b"#to_hash gives "), Part::ClassOf(hash), Part::Text(b")")],
                    native_exception,
                );
            }
        }
        coerce_value(env, value, ValueConversion::String, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// Advances past one character in `encoding`; false when the bytes there
// aren't a valid character.
unsafe fn nat_rust_next_scrub_chunk(string: *mut c_void, encoding: *mut c_void, offset: *mut usize) -> bool {
    extern "C" {
        fn nat_rust_encoding_next_codepoint(encoding: usize, bytes: *const u8, length: usize, index: *mut usize, size: *mut c_int, codepoint: *mut i64) -> bool;
    }
    let (mut size, mut codepoint) = (0, 0);
    unsafe { nat_rust_encoding_next_codepoint(encoding_number(encoding), string_bytes_address(string), string_length_at(string), offset, &mut size, &mut codepoint) }
}

// U+FFFD where the encoding has it, else "?".
unsafe fn nat_rust_default_scrub_replacement(encoding: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::encoding::{nat_rust_encoding_codepoint, CodepointOperation};
    let number = unsafe { encoding_number(encoding) };
    let mut bytes = [0u8; 4];
    let length = if nat_rust_encoding_codepoint(number, CodepointOperation::InRange, 0xFFFD) != 0 {
        unsafe { crate::encoding::nat_rust_encoding_encode(number, 0xFFFD, bytes.as_mut_ptr()) }
    } else {
        bytes[0] = b'?';
        1
    };
    unsafe { write_value_outcome(string_from_bytes(bytes.as_ptr(), length, encoding, native_exception), payload) }
}

unsafe fn nat_rust_check_scrub_replacement(env: *mut c_void, encoding: *mut c_void, replacement: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = (|| {
        if !string_is_valid(replacement) {
            let inspected = crate::send_with_arguments(env, Value::from_bits(replacement as u64), c"inspect", &[], native_exception)?;
            return raise(env, c"ArgumentError", &[Part::Text(b"replacement must be valid byte sequence '"), Part::Display(inspected), Part::Text(b"'")], native_exception);
        }
        let replacement_encoding = unsafe { string_encoding(replacement) };
        let ascii_only = unsafe { nat_rust_string_ascii_only(replacement) };
        if replacement_encoding != encoding && !(crate::encoding::is_ascii_compatible(unsafe { encoding_number(encoding) }) && ascii_only) {
            return incompatible_encodings(env, encoding, replacement_encoding, native_exception);
        }
        Ok(0)
    })();
    unsafe { write_outcome(outcome, payload) }
}

// The element after `offset` for each_char, each_codepoint, codepoints, and
// each_grapheme_cluster, moving past it; nil at the end.
unsafe fn nat_rust_next_string_element(
    env: *mut c_void, string: *mut c_void, mode: StringIteration, offset: *mut usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::encoding::{nat_rust_encoding_next_char, nat_rust_encoding_next_codepoint, nat_rust_encoding_next_grapheme_cluster};
    let outcome = (|| {
        let encoding = unsafe { string_encoding(string) };
        let number = unsafe { encoding_number(encoding) };
        let bytes = unsafe { string_bytes_address(string) };
        let length = unsafe { string_length_at(string) };
        let start = unsafe { offset.read() };
        match mode {
            StringIteration::Character | StringIteration::EachCodepoint => {
                let mut size = 0;
                unsafe { nat_rust_encoding_next_char(number, bytes, length, offset, &mut size) };
                if size == 0 {
                    return Ok(Value::NIL);
                }
                let character = string_from_bytes(bytes.wrapping_add(start), size, encoding, native_exception)?;
                if matches!(mode, StringIteration::Character) {
                    return Ok(character);
                }
                let character = character.to_bits() as *mut c_void;
                if !string_is_valid(character) {
                    return invalid_byte_sequence(env, encoding, native_exception);
                }
                let mut detail = 0;
                let status = unsafe { nat_rust_string_ord(env, character, native_exception, &mut detail) };
                read_value_outcome(status, detail)
            }
            StringIteration::Codepoint => {
                let (mut size, mut codepoint) = (0, 0);
                if !unsafe { nat_rust_encoding_next_codepoint(number, bytes, length, offset, &mut size, &mut codepoint) } {
                    return invalid_byte_sequence(env, encoding, native_exception);
                }
                Ok(if size == 0 { Value::NIL } else { Value::from_fixnum(codepoint) })
            }
            StringIteration::Grapheme => {
                let size = unsafe { nat_rust_encoding_next_grapheme_cluster(number, bytes, length, offset) };
                if size == 0 {
                    return Ok(Value::NIL);
                }
                string_from_bytes(bytes.wrapping_add(start), size, encoding, native_exception)
            }
            StringIteration::Byte => unsafe { abort() },
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// each_line without a block: an enumerator over the same arguments, with
// chomp: passed as a keyword when it's truthy.
unsafe fn nat_rust_string_line_enumerator(
    env: *mut c_void, string: *mut c_void, separator: Value, supplied: bool, chomp: Value, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let method = crate::value::intern_method_name(c"each_line", native_exception)?;
        let mut arguments = [method, Value::NIL, Value::NIL];
        let mut count: usize = 1;
        if supplied {
            if let Some(slot) = arguments.get_mut(count) {
                *slot = separator;
            }
            count = count.wrapping_add(1);
        }
        let keywords = chomp.is_truthy();
        if keywords {
            let options = crate::hash_object::create_hash(native_exception)?;
            let key = crate::value::intern_method_name(c"chomp", native_exception)?;
            crate::hash_object::store_entry(env, options, key, chomp, native_exception)?;
            if let Some(slot) = arguments.get_mut(count) {
                *slot = options;
            }
            count = count.wrapping_add(1);
        }
        let used = arguments.get(..count).unwrap_or(&[]);
        let source = crate::args::ArgsSource::tagged(used);
        let frame = unsafe { crate::args::Args::push(&source, used.len(), keywords, native_exception) }?;
        crate::send_frame(env, Value::from_bits(string as u64), c"enum_for", &frame, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_string_upto_enumerator(
    env: *mut c_void, source: *mut c_void, target: Value, exclusive: Value, has_exclusive: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let method = crate::value::intern_method_name(c"upto", native_exception)?;
        let source = Value::from_bits(source as u64);
        if has_exclusive {
            crate::send_with_arguments(env, source, c"enum_for", &[method, target, exclusive], native_exception)
        } else {
            crate::send_with_arguments(env, source, c"enum_for", &[method, target], native_exception)
        }
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

// A scan pattern: a Regexp as is, or a String quoted into one.
fn scan_pattern(env: *mut c_void, argument: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    if unsafe { crate::object::nat_rust_value_type(argument) } == crate::object::REGEXP {
        return Ok(argument);
    }
    let text = coerce_value(env, argument, ValueConversion::String, native_exception)?;
    let mut detail = 0;
    let status = unsafe { crate::regexp_object::nat_rust_regexp_quote(env, text, native_exception, &mut detail) };
    let quoted = read_value_outcome(status, detail)?;
    crate::regexp_object::compile_regexp(env, quoted, native_exception)
}

// Before matching `pattern` against `haystack`: the Regexp must be
// initialized, the haystack valid, and their encodings compatible.
fn check_search_regexp(env: *mut c_void, haystack: *mut c_void, pattern: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let needle = crate::regexp_object::initialized_pattern(env, pattern, native_exception)?;
    if !string_is_valid(haystack) {
        return invalid_byte_sequence(env, unsafe { string_encoding(haystack) }, native_exception);
    }
    if unsafe { crate::encoding::nat_rust_compatible_string_encodings(haystack, needle) }.is_null() {
        use crate::errors::{raise, Part};
        return raise(
            env, c"Encoding::CompatibilityError",
            &[
                Part::Text(b"incompatible encoding regexp match ("),
                Part::CPointer(encoding_name(unsafe { string_encoding(needle) })),
                Part::Text(b" regexp with "),
                Part::CPointer(encoding_name(unsafe { string_encoding(haystack) })),
                Part::Text(b" string)"),
            ],
            native_exception,
        );
    }
    Ok(())
}

unsafe fn nat_rust_succ_previous_character(encoding: *const c_void, bytes: *const u8, length: usize, offset: usize) -> usize {
    unsafe { crate::onigmo::previous_character(encoding.cast(), bytes, length, offset) }
}

unsafe fn nat_rust_succ_character_length(encoding: *const c_void, bytes: *const u8, length: usize) -> c_int {
    unsafe { crate::onigmo::character_length(encoding.cast(), bytes, bytes.wrapping_add(length)) }
}

unsafe fn nat_rust_succ_codepoint(encoding: *const c_void, bytes: *const u8, length: usize) -> u32 {
    unsafe { crate::onigmo::to_codepoint(encoding.cast(), bytes, bytes.wrapping_add(length)) }
}

// Writes `codepoint` when it takes `expected` bytes; returns its length.
unsafe fn nat_rust_succ_codepoint_bytes(encoding: *const c_void, codepoint: u32, bytes: *mut u8, expected: c_int) -> c_int {
    let length = crate::onigmo::codepoint_length(encoding.cast(), codepoint);
    if length == expected {
        return unsafe { crate::onigmo::write_codepoint(encoding.cast(), codepoint, bytes) };
    }
    length
}

// 2 for a digit, 1 for a letter, 0 otherwise.
unsafe fn nat_rust_succ_character_kind(encoding: *const c_void, codepoint: u32) -> u8 {
    if crate::onigmo::is_digit(encoding.cast(), codepoint) {
        2
    } else if crate::onigmo::is_alpha(encoding.cast(), codepoint) {
        1
    } else {
        0
    }
}

// String#succ. BIG5 uses Onigmo's BIG5 tables here though it otherwise
// matches as ASCII.
fn string_successor(string: *mut c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let encoding = unsafe { string_encoding(string) };
    let number = unsafe { encoding_number(encoding) };
    let length = unsafe { string_length_at(string) };
    if length == 0 {
        return string_from_bytes(core::ptr::null(), 0, encoding, native_exception);
    }
    let onig = if number == 57 { crate::onigmo::big5() } else { crate::onigmo::onig_encoding(number) };
    let (result, output) = allocate_sized_string(length.wrapping_add(crate::onigmo::CODE_TO_MBC_MAXLEN), encoding, native_exception)?;
    let written = unsafe {
        nat_rust_successive_string(string_bytes_address(string), length, onig.cast(), crate::onigmo::min_length(onig) > 1, number == 2, output.cast())
    };
    unsafe { nat_rust_truncate_string(result.to_bits() as *mut c_void, written) };
    Ok(result)
}

// Case-maps the character at `offset` into `out`, moving past it. Characters
// an ASCII-only mapping or an ASCII-only encoding can't change are copied.
unsafe fn nat_rust_map_string_case_character(
    env: *mut c_void, string: *mut c_void, offset: *mut usize, operation: StringCase, flags: u8, out: *mut u8, capacity: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    use crate::onigmo::*;
    let outcome = (|| {
        let encoding = unsafe { string_encoding(string) };
        let number = unsafe { encoding_number(encoding) };
        let bytes = unsafe { string_bytes_address(string) };
        let start = unsafe { offset.read() };
        let mut size = 0;
        let valid = unsafe { crate::encoding::nat_rust_encoding_next_char(number, bytes, string_length_at(string), offset, &mut size) };
        if !valid || size == 0 {
            return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"input string invalid")], native_exception);
        }
        let character = bytes.wrapping_add(start);
        let onig = onig_encoding(number);
        let ascii_only = flags & CASE_ASCII != 0 && unsafe { crate::encoding::nat_rust_encoding_decode(number, character, size) } >= 128;
        if ascii_only || (onig == ascii() && (size != 1 || unsafe { character.read() } >= 128)) {
            if size > capacity {
                unsafe { abort() };
            }
            unsafe { memmove(out.cast(), character.cast(), size) };
            return Ok(size as u64);
        }
        let mut options = 0;
        if matches!(operation, StringCase::Title) {
            options |= CASE_TITLECASE;
        }
        if !matches!(operation, StringCase::Lower) {
            options |= CASE_UPCASE;
        }
        if matches!(operation, StringCase::Swap | StringCase::Lower) {
            options |= CASE_DOWNCASE;
        }
        if flags & CASE_ASCII != 0 {
            options |= CASE_ASCII_ONLY;
        }
        if flags & CASE_TURKIC != 0 {
            options |= CASE_FOLD_TURKISH_AZERI;
        }
        if flags & CASE_LITHUANIAN != 0 {
            options |= CASE_FOLD_LITHUANIAN;
        }
        if flags & self::CASE_FOLD != 0 {
            options = (options & !CASE_DOWNCASE) | crate::onigmo::CASE_FOLD;
        }
        let mut cursor = character;
        let written = unsafe { case_map(onig, &mut options, &mut cursor, character.wrapping_add(size), out, out.wrapping_add(capacity)) };
        if written < 0 {
            return crate::errors::raise(env, c"ArgumentError", &[crate::errors::Part::Text(b"input string invalid")], native_exception);
        }
        Ok(written as u64)
    })();
    unsafe { write_outcome(outcome, payload) }
}

fn string_data(string: *mut c_void) -> *mut StringData {
    nat_rust_string_data(string).cast()
}

fn out_of_memory<T>(native_exception: *mut c_void) -> RubyResult<T> {
    crate::errors::raise(core::ptr::null_mut(), c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")], native_exception)
}

// Edits to the bytes forget whether they're valid in the encoding.
fn forget_validity(string: *mut c_void) {
    unsafe { (*string_data(string)).validity = 0 };
}

/// Appends bytes to a String.
pub(crate) fn append_bytes(string: *mut c_void, bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<()> {
    let appended = {
        let _lock = crate::gc::GcLock::new();
        let buffer = unsafe { &mut (*string_data(string)).buffer };
        buffer.insert(buffer.length, bytes, length)
    };
    if !appended {
        return out_of_memory(native_exception);
    }
    forget_validity(string);
    Ok(())
}

/// Replaces the bytes of a String.
pub(crate) fn set_bytes(string: *mut c_void, bytes: *const u8, length: usize, native_exception: *mut c_void) -> RubyResult<()> {
    let set = {
        let _lock = crate::gc::GcLock::new();
        unsafe { (*string_data(string)).buffer.set(bytes, length) }
    };
    if !set {
        return out_of_memory(native_exception);
    }
    forget_validity(string);
    Ok(())
}

pub(crate) fn set_encoding(string: *mut c_void, encoding: *mut c_void) {
    unsafe { (*string_data(string)).encoding = encoding };
    forget_validity(string);
}

pub(crate) fn truncate_bytes(string: *mut c_void, length: usize) {
    unsafe { (*string_data(string)).buffer.truncate(length) };
    forget_validity(string);
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    extern "C" {
        fn free(pointer: *mut c_void);
    }
    unsafe { free((*nat_rust_string_data(object).cast::<StringData>()).buffer.bytes.cast()) };
}

pub(crate) unsafe fn string_encoding_index(string: *mut c_void) -> usize {
    unsafe { encoding_number(string_encoding(string)) }
}

// object_layout.cpp checks this offset.
pub(crate) unsafe fn string_is_chilled(string: *const c_void) -> bool {
    unsafe { *((string as *const u8).wrapping_add(80) as *const u32) != 0 }
}

unsafe extern "C" fn string_size_block(_: *mut c_void, string: Value, _: Value, _: *mut c_void, payload: *mut u64) -> Status {
    unsafe { payload.write(Value::from_nonnegative_fixnum(character_count(string.to_bits() as *mut c_void)).to_bits()) };
    Status::Ok
}

unsafe extern "C" fn string_bytesize_block(_: *mut c_void, string: Value, _: Value, _: *mut c_void, payload: *mut u64) -> Status {
    unsafe { payload.write(Value::from_nonnegative_fixnum(string_length_at(string.to_bits() as *mut c_void)).to_bits()) };
    Status::Ok
}
