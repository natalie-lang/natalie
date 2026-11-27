use crate::{
    args::nat_rust_argument_value, array_object::ArrayHandle,
    array_storage::{range_width, resolve_index, MAX_CAPACITY},
    hash_object::{create_hash, store_pair},
    regexp_object::capture_labels,
    append_hash, box_hash, nat_rust_visit_cell, read_outcome, read_value_outcome,
    nat_rust_string_append_parts, nat_rust_string_create,
    string_object::{byte_character_index, byte_character_span, byte_span_character_count, coerce_string_index, copy_string_span, range_endpoints},
    write_value_outcome, Block, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::null_mut;

// A MatchData is an object header followed by this state. Rust lays the
// object out itself; there's no C++ class. The state owns the region.
#[repr(C)]
struct MatchDataState {
    region: *mut OnigRegion,
    subject: *mut c_void,
    regexp: *mut c_void,
}

// The leading fields of Onigmo's OnigRegion.
#[repr(C)]
struct OnigRegion {
    allocated: c_int,
    num_regs: c_int,
    beg: *mut isize,
    end: *mut isize,
}

const MATCH_DATA_OFFSET: usize = 48;
const MATCH_DATA_SIZE: usize = MATCH_DATA_OFFSET + core::mem::size_of::<MatchDataState>();
const MATCH_DATA: c_int = 22;

fn state_of(matched: *const c_void) -> *mut MatchDataState {
    matched.cast::<u8>().wrapping_add(MATCH_DATA_OFFSET).cast_mut().cast()
}

fn allocate_match_data(klass: *mut c_void, state: MatchDataState, ne: *mut c_void) -> RubyResult<Value> {
    let cell = match crate::object::allocate_object(klass, MATCH_DATA, MATCH_DATA_SIZE, ne) {
        Ok(cell) => cell,
        Err(error) => {
            if !state.region.is_null() {
                unsafe { onig_region_free(state.region.cast(), 1) };
            }
            return Err(error);
        }
    };
    unsafe { state_of(cell.cast()).write(state) };
    Ok(Value::from_bits(cell as u64))
}

/// MatchData.allocate.
///
/// # Safety
///
/// `klass` must be a live class and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_construct_match_data(klass: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = MatchDataState { region: null_mut(), subject: null_mut(), regexp: null_mut() };
    unsafe { write_value_outcome(allocate_match_data(klass.to_bits() as *mut c_void, state, native_exception), payload) }
}

/// A new MatchData that takes ownership of `region`. The subject is a frozen
/// string the caller won't change.
///
/// # Safety
///
/// The region, subject, and regexp must be live and the outcome slots
/// writable.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_new_match_data(
    region: *mut c_void, subject: *mut c_void, regexp: *mut c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::MatchData) };
    let state = MatchDataState { region: region.cast(), subject, regexp };
    unsafe { write_value_outcome(allocate_match_data(klass, state, native_exception), payload) }
}

/// A copy of a MatchData with its own region, for dup and clone.
///
/// # Safety
///
/// `source` must be a live MatchData and the outcome slots writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_copy_match_data(env: *mut c_void, source: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let original = unsafe { &*state_of(match_pointer(source)) };
        let mut region = null_mut();
        if !original.region.is_null() {
            region = unsafe { nat_rust_copy_match_region(original.region.cast()) };
            if region.is_null() {
                return crate::errors::raise(env, c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")], native_exception);
            }
        }
        let state = MatchDataState { region: region.cast(), subject: original.subject, regexp: original.regexp };
        let copy = allocate_match_data(core::ptr::null_mut(), state, native_exception)?;
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(copy.to_bits() as *const c_void),
                crate::object::object_header(source.to_bits() as *const c_void),
            )
        };
        Ok(copy)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let state = unsafe { &mut *state_of(object) };
    if !state.region.is_null() {
        unsafe { onig_region_free(state.region.cast(), 1) };
        state.region = null_mut();
    }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = unsafe { &*state_of(object) };
    let children = [state.subject, state.regexp];
    let mut index = 0;
    while let Some(&child) = children.get(index) {
        if !child.is_null() {
            let status = unsafe { nat_rust_visit_cell(visitor, child, native_exception, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

/// # Safety
///
/// `matched` must be a live MatchData.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_data_region(matched: *const c_void) -> *mut c_void {
    unsafe { (*state_of(matched)).region.cast() }
}

/// # Safety
///
/// `matched` must be a live MatchData.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_data_subject(matched: *const c_void) -> *mut c_void {
    unsafe { (*state_of(matched)).subject }
}

/// # Safety
///
/// `matched` must be a live MatchData.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_data_regexp(matched: *const c_void) -> *mut c_void {
    unsafe { (*state_of(matched)).regexp }
}

pub(crate) unsafe fn nat_rust_match_capture_count(matched: *const c_void) -> usize {
    let region = unsafe { (*state_of(matched)).region };
    if region.is_null() { 0 } else { unsafe { (*region).num_regs as usize } }
}

pub(crate) unsafe fn nat_rust_match_subject(matched: *const c_void) -> *mut c_void {
    unsafe { (*state_of(matched)).subject }
}

// The byte offsets of a capture, or -1 for both when the index is past the
// last group.
unsafe fn nat_rust_match_capture_span(matched: *const c_void, index: usize, end: *mut isize) -> isize {
    if index >= unsafe { nat_rust_match_capture_count(matched) } {
        unsafe { end.write(-1) };
        return -1;
    }
    let region = unsafe { &*(*state_of(matched)).region };
    unsafe {
        end.write(region.end.wrapping_add(index).read());
        region.beg.wrapping_add(index).read()
    }
}

unsafe fn nat_rust_match_regexp(matched: *const c_void) -> Value {
    let regexp = unsafe { (*state_of(matched)).regexp };
    if regexp.is_null() { Value::NIL } else { Value::from_bits(regexp as u64) }
}

/// The capture at `index`, as `$~[index]` reads it.
pub(crate) fn match_group(matched: Value, index: i64, native_exception: *mut c_void) -> RubyResult<Value> {
    let pointer = match_pointer(matched);
    single_capture(pointer, unsafe { nat_rust_match_capture_count(pointer) }, index, native_exception)
}

pub(crate) fn match_group_count(matched: Value) -> usize {
    unsafe { nat_rust_match_capture_count(match_pointer(matched)) }
}

/// The byte span of the whole match.
pub(crate) fn match_byte_span(matched: Value) -> (usize, usize) {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(match_pointer(matched), 0, &mut end) };
    (begin as usize, end as usize)
}

/// What String#scan yields for a match: its captures, or the whole match
/// when there are none.
pub(crate) fn scan_result(matched: Value, native_exception: *mut c_void) -> RubyResult<Value> {
    let pointer = match_pointer(matched);
    let count = unsafe { nat_rust_match_capture_count(pointer) };
    if count > 1 {
        return capture_array(pointer, 1, count.wrapping_sub(1), native_exception);
    }
    single_capture(pointer, count, 0, native_exception)
}

extern "C" {
    fn onig_region_free(region: *mut c_void, free_self: c_int);
    fn nat_rust_collect_array_element(
        array: Value, value: Value, native_exception: *mut c_void, payload: *mut u64,
    ) -> Status;
}

extern "C" {
    fn onig_region_new() -> *mut c_void;
    fn onig_region_copy(destination: *mut OnigRegion, source: *const OnigRegion);
    fn onig_number_of_names(compiled: *const c_void) -> c_int;
    fn onig_name_to_backref_number(compiled: *mut c_void, name: *const u8, name_end: *const u8, region: *const OnigRegion) -> c_int;
}

// A copy of a match region, or null when Onigmo can't allocate one.
unsafe fn nat_rust_copy_match_region(source: *const c_void) -> *mut c_void {
    let source = source.cast::<OnigRegion>();
    let copy = unsafe { onig_region_new() }.cast::<OnigRegion>();
    if copy.is_null() {
        return null_mut();
    }
    unsafe { onig_region_copy(copy, source) };
    if unsafe { (*copy).num_regs != (*source).num_regs } {
        unsafe { onig_region_free(copy.cast(), 1) };
        return null_mut();
    }
    copy.cast()
}

// Whether two MatchData have eql? subjects and equal Regexps.
unsafe fn nat_rust_match_inputs_equal(left: *const c_void, right: *const c_void) -> bool {
    let (left, right) = unsafe { (&*state_of(left), &*state_of(right)) };
    !left.subject.is_null()
        && !right.subject.is_null()
        && unsafe { crate::string_object::nat_rust_string_eql(left.subject, Value::from_bits(right.subject as u64)) }
        && !left.regexp.is_null()
        && !right.regexp.is_null()
        && crate::regexp_object::regexps_equal(left.regexp, right.regexp)
}

unsafe fn nat_rust_match_hash_inputs(env: *mut c_void, matched: *const c_void, regexp_digest: *mut i64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let state = unsafe { &*state_of(matched) };
    let outcome = (|| {
        let digest = if state.regexp.is_null() { 0 } else { crate::regexp_object::regexp_digest(env, state.regexp, native_exception)? };
        unsafe { regexp_digest.write(digest) };
        if state.subject.is_null() {
            return Ok(0);
        }
        let subject = state.subject;
        Ok(u64::from(crate::kernel_module::djb2(unsafe { crate::string_object::string_bytes_address(subject) }, unsafe {
            crate::string_object::string_length_at(subject)
        })))
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_match_append_capture_number(output: Value, number: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let mut digits = [0u8; 20];
    let mut start = digits.len();
    let mut rest = number;
    loop {
        start = start.wrapping_sub(1);
        if let Some(slot) = digits.get_mut(start) {
            *slot = b'0'.wrapping_add((rest % 10) as u8);
        }
        rest /= 10;
        if rest == 0 || start == 0 {
            break;
        }
    }
    let count = digits.len().wrapping_sub(start);
    let outcome = crate::string_object::append_bytes(output.to_bits() as *mut c_void, digits.as_ptr().wrapping_add(start), count, native_exception).map(|_| 0);
    unsafe { crate::write_outcome(outcome, payload) }
}

unsafe fn nat_rust_match_append_inspected(env: *mut c_void, output: Value, value: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = crate::send_with_arguments(env, value, c"inspect", &[], native_exception)
        .and_then(|inspected| crate::send_with_arguments(env, output, c"<<", &[inspected], native_exception))
        .map(|_| 0);
    unsafe { crate::write_outcome(outcome, payload) }
}

pub(crate) unsafe fn nat_rust_match_named_count(matched: *const c_void) -> usize {
    let regexp = unsafe { (*state_of(matched)).regexp };
    if regexp.is_null() {
        return 0;
    }
    unsafe { onig_number_of_names(crate::regexp_object::regexp_engine(regexp)) as usize }
}

unsafe fn nat_rust_match_list_names(env: *mut c_void, matched: *const c_void, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let regexp = unsafe { (*state_of(matched)).regexp };
    let outcome = if regexp.is_null() {
        ArrayHandle::create(0, native_exception).map(|(_, array)| array)
    } else {
        crate::regexp_object::regexp_names(env, regexp, native_exception)
    };
    unsafe { write_value_outcome(outcome, payload) }
}

unsafe fn nat_rust_match_key_at(keys: Value, index: usize, value: *mut Value) -> bool {
    match ArrayHandle::from_value(keys).and_then(|array| array.get(index)) {
        Some(key) => {
            unsafe { value.write(key) };
            true
        }
        None => false,
    }
}

unsafe fn nat_rust_match_symbolize_key(env: *mut c_void, key: Value, native_exception: *mut c_void, payload: *mut u64) -> Status {
    unsafe { write_value_outcome(crate::send_with_arguments(env, key, c"to_sym", &[], native_exception), payload) }
}

// The group number for a capture name, or u64::MAX when there's no such
// group and missing_ok is set.
unsafe fn nat_rust_lookup_capture_name(env: *mut c_void, matched: *const c_void, name: Value, missing_ok: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    let outcome = (|| {
        let kind = unsafe { crate::object::nat_rust_value_type(name) };
        let (bytes, length) = if kind == crate::object::STRING {
            let pointer = name.to_bits() as *mut c_void;
            unsafe { (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer)) }
        } else if kind == crate::object::SYMBOL {
            let mut length = 0;
            let bytes = unsafe { crate::symbol_object::nat_rust_symbol_bytes(name.to_bits() as *const c_void, &mut length) };
            (bytes, length)
        } else {
            return Ok(u64::MAX);
        };
        let state = unsafe { &*state_of(matched) };
        let index = unsafe { onig_name_to_backref_number(crate::regexp_object::regexp_engine(state.regexp), bytes, bytes.wrapping_add(length), state.region) };
        if index < 0 {
            if !missing_ok {
                use crate::errors::Part;
                return crate::errors::raise(env, c"IndexError", &[Part::Text(b"undefined group name reference: "), Part::Bytes(bytes, length)], native_exception);
            }
            return Ok(u64::MAX);
        }
        Ok(index as u64)
    })();
    unsafe { crate::write_outcome(outcome, payload) }
}

fn append_inspect_part(
    output: Value, prefix: *const c_char, label: Value, suffix: *const c_char, native_exception: *mut c_void,
) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_string_append_parts(output, prefix, label, suffix, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

/// # Safety
///
/// The environment and MatchData remain live across callbacks and allocations.
/// The caller supplies writable outcomes.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_inspect(
    env: *mut c_void, matched: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut detail = 0;
        let count = unsafe { nat_rust_match_capture_count(matched) };
        let regexp = unsafe { nat_rust_match_regexp(matched) };
        let labels = capture_labels(env, regexp, count, native_exception)?;
        let status = unsafe { nat_rust_string_create(c"#<MatchData".as_ptr(), false, native_exception, &mut detail) };
        let output = read_value_outcome(status, detail)?;
        let none = core::ptr::null();
        let mut index = 0;
        while index < count {
            append_inspect_part(output, c" ".as_ptr(), Value::NIL, none, native_exception)?;
            if index > 0 {
                let mut label = Value::NIL;
                if !labels.is_nil() {
                    unsafe { nat_rust_match_key_at(labels, index, &mut label) };
                }
                if label.is_nil() {
                    let status = unsafe { nat_rust_match_append_capture_number(output, index, native_exception, &mut detail) };
                    read_outcome(status, detail)?;
                }
                append_inspect_part(output, none, label, c":".as_ptr(), native_exception)?;
            }
            let value = capture(matched, index, native_exception)?;
            let status = unsafe { nat_rust_match_append_inspected(env, output, value, native_exception, &mut detail) };
            read_outcome(status, detail)?;
            index = index.wrapping_add(1);
        }
        append_inspect_part(output, c">".as_ptr(), Value::NIL, none, native_exception)?;
        Ok(output)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

/// # Safety
///
/// Both pointers refer to live MatchData objects.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_equal(left: *const c_void, right: *const c_void) -> bool {
    if left == right {
        return true;
    }
    let count = unsafe { nat_rust_match_capture_count(left) };
    if count != unsafe { nat_rust_match_capture_count(right) } || !unsafe { nat_rust_match_inputs_equal(left, right) } {
        return false;
    }
    let mut index = 0;
    while index < count {
        let (mut left_end, mut right_end) = (0, 0);
        let left_begin = unsafe { nat_rust_match_capture_span(left, index, &mut left_end) };
        let right_begin = unsafe { nat_rust_match_capture_span(right, index, &mut right_end) };
        if left_begin != right_begin || left_end != right_end {
            return false;
        }
        index = index.wrapping_add(1);
    }
    true
}

/// # Safety
///
/// The caller supplies a live MatchData object, environment and outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_hash(
    env: *mut c_void, matched: *const c_void, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let outcome = (|| {
        let mut regexp_digest = 0;
        let mut detail = 0;
        let status = unsafe { nat_rust_match_hash_inputs(env, matched, &mut regexp_digest, native_exception, &mut detail) };
        let subject_digest = read_outcome(status, detail)? as i64;
        let count = unsafe { nat_rust_match_capture_count(matched) };
        let mut digest = append_hash(append_hash(subject_digest, regexp_digest), count as i64);
        let mut index = 0;
        while index < count {
            let mut end = 0;
            let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
            digest = append_hash(append_hash(digest, begin as i64), end as i64);
            index = index.wrapping_add(1);
        }
        box_hash(digest, native_exception)
    })();
    unsafe { write_value_outcome(outcome, payload) }
}

fn capture_span(matched: *const c_void, index: usize) -> Option<(usize, usize)> {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
    (begin >= 0).then(|| (begin as usize, end.max(begin).wrapping_sub(begin) as usize))
}

pub(crate) fn capture(matched: *const c_void, index: usize, native_exception: *mut c_void) -> RubyResult<Value> {
    let Some((start, length)) = capture_span(matched, index) else { return Ok(Value::NIL) };
    let subject = unsafe { nat_rust_match_subject(matched) };
    copy_string_span(subject, start, length, native_exception)
}

pub(crate) fn last_capture(matched: *const c_void, native_exception: *mut c_void) -> RubyResult<Value> {
    let mut index = unsafe { nat_rust_match_capture_count(matched) };
    while index > 1 {
        index = index.wrapping_sub(1);
        let found = capture(matched, index, native_exception)?;
        if !found.is_nil() {
            return Ok(found);
        }
    }
    Ok(Value::NIL)
}

pub(crate) fn first_capture_begin(matched: *const c_void) -> Value {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, 0, &mut end) };
    let subject = unsafe { nat_rust_match_subject(matched) };
    Value::from_nonnegative_fixnum(byte_character_index(subject, begin as usize))
}

fn single_capture_index(length: usize, index: i64) -> Option<usize> {
    // Negative single subscripts select captures only. A capture array may
    // include the entire match through the same negative starting position.
    if index < 0 && index.unsigned_abs() == length as u64 {
        return None;
    }
    resolve_index(length, index)
}

fn single_capture(
    matched: *const c_void, length: usize, index: i64, native_exception: *mut c_void,
) -> RubyResult<Value> {
    match single_capture_index(length, index) {
        Some(index) => capture(matched, index, native_exception),
        None => Ok(Value::NIL),
    }
}

fn append_capture_value(array: Value, value: Value, native_exception: *mut c_void) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_collect_array_element(array, value, native_exception, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

fn append_captures(
    array: Value, matched: *const c_void, start: usize, count: usize, native_exception: *mut c_void,
) -> RubyResult<()> {
    let end = start.wrapping_add(count);
    let mut index = start;
    while index < end {
        let value = capture(matched, index, native_exception)?;
        append_capture_value(array, value, native_exception)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn capture_array(
    matched: *const c_void, start: usize, count: usize, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let (_, array) = ArrayHandle::create(count, native_exception)?;
    append_captures(array, matched, start, count, native_exception)?;
    Ok(array)
}

fn slice_start(length: usize, index: i64) -> Option<usize> {
    if index == length as i64 { Some(length) } else { resolve_index(length, index) }
}

fn capture_index(
    env: *mut c_void, matched: *const c_void, key: Value, native_exception: *mut c_void,
) -> RubyResult<i64> {
    let mut detail = 0;
    let status = unsafe { nat_rust_lookup_capture_name(env, matched, key, false, native_exception, &mut detail) };
    let named = read_outcome(status, detail)?;
    if named != u64::MAX {
        return Ok(named as i64);
    }
    let index = coerce_string_index(env, key, native_exception)?;
    if i32::try_from(index).is_err() {
        let status = unsafe { match_capture_index_error(env, index, native_exception, &mut detail) };
        read_outcome(status, detail)?;
    }
    Ok(index)
}

fn capture_key(
    env: *mut c_void, matched: *const c_void, length: usize, key: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    single_capture(matched, length, capture_index(env, matched, key, native_exception)?, native_exception)
}

pub(crate) fn lookup_capture(
    env: *mut c_void, matched: Value, key: Value, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let matched = matched.to_bits() as *const c_void;
    let length = unsafe { nat_rust_match_capture_count(matched) };
    capture_key(env, matched, length, key, native_exception)
}

pub(crate) enum CaptureSpan {
    Matched(usize, usize),
    OutOfBounds(i64),
    Unmatched(usize),
}

pub(crate) fn lookup_capture_span(
    env: *mut c_void, matched: Value, key: Option<Value>, native_exception: *mut c_void,
) -> RubyResult<CaptureSpan> {
    let matched = matched.to_bits() as *const c_void;
    let index = if let Some(key) = key {
        let length = unsafe { nat_rust_match_capture_count(matched) };
        let key = capture_index(env, matched, key, native_exception)?;
        let Some(index) = single_capture_index(length, key) else { return Ok(CaptureSpan::OutOfBounds(key)) };
        index
    } else {
        0
    };
    Ok(match capture_span(matched, index) {
        Some((start, length)) => CaptureSpan::Matched(start, length),
        None => CaptureSpan::Unmatched(index),
    })
}

fn required_capture_index(
    env: *mut c_void, matched: *const c_void, key: Value, native_exception: *mut c_void,
) -> RubyResult<usize> {
    let index = capture_index(env, matched, key, native_exception)?;
    if index < 0 || index as usize >= unsafe { nat_rust_match_capture_count(matched) } {
        let mut detail = 0;
        let status = unsafe { match_capture_bounds_error(env, index, native_exception, &mut detail) };
        read_outcome(status, detail)?;
    }
    Ok(index as usize)
}

fn capture_range(
    env: *mut c_void, length: usize, (begin, end, exclude_end): (Value, Value, bool),
    native_exception: *mut c_void,
) -> RubyResult<Option<(usize, usize)>> {
    let first = if begin.is_nil() { 0 } else { coerce_string_index(env, begin, native_exception)? };
    let last = if end.is_nil() { -1 } else { coerce_string_index(env, end, native_exception)? };
    let start = if first < 0 {
        let Some(start) = resolve_index(length, first) else { return Ok(None) };
        start
    } else {
        first as usize
    };
    let width = range_width(length, start as i64, last, end.is_nil() || !exclude_end) as usize;
    Ok(Some((start, width)))
}

/// # Safety
///
/// The caller keeps MatchData, the environment, and optional key array live
/// across name lookup and allocation and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_named_hash(
    env: *mut c_void, matched: *const c_void, keys: Value, symbolize: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let mut detail = 0;
        let requested = !keys.is_nil();
        let named_count = unsafe { nat_rust_match_named_count(matched) };
        let count = if requested {
            let Some(array) = ArrayHandle::from_value(keys) else {
                let status = unsafe { match_named_type_error(env, keys, false, native_exception, &mut detail) };
                return read_value_outcome(status, detail);
            };
            array.len()
        } else {
            named_count
        };
        let hash = create_hash(native_exception)?;
        if count == 0 || count > named_count {
            return Ok(hash);
        }
        let keys = if requested {
            keys
        } else {
            let status = unsafe { nat_rust_match_list_names(env, matched, native_exception, &mut detail) };
            read_value_outcome(status, detail)?
        };
        let mut index = 0;
        let mut name = Value::NIL;
        while index < count && unsafe { nat_rust_match_key_at(keys, index, &mut name) } {
            if requested && !unsafe { crate::object::is_symbol(name) } {
                let status = unsafe { match_named_type_error(env, name, true, native_exception, &mut detail) };
                return read_value_outcome(status, detail);
            }
            let status = unsafe { nat_rust_lookup_capture_name(env, matched, name, requested, native_exception, &mut detail) };
            let capture_index = read_outcome(status, detail)?;
            if capture_index == u64::MAX {
                break;
            }
            let key = if symbolize && !requested {
                let status = unsafe { nat_rust_match_symbolize_key(env, name, native_exception, &mut detail) };
                read_value_outcome(status, detail)?
            } else {
                name
            };
            let value = capture(matched, capture_index as usize, native_exception)?;
            store_pair(env, hash, key, value, native_exception)?;
            index = index.wrapping_add(1);
        }
        Ok(hash)
    })();
    unsafe { write_value_outcome(result, payload) }
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum CaptureOffsets {
    Begin,
    End,
    Characters,
    Bytes,
}

/// # Safety
///
/// The caller keeps MatchData and the key live across coercion and allocation.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture_offsets(
    env: *mut c_void, matched: *const c_void, key: Value, operation: CaptureOffsets,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let index = required_capture_index(env, matched, key, native_exception)?;
        let mut end = 0;
        let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
        let subject = unsafe { nat_rust_match_subject(matched) };
        let (left, right) = if begin < 0 {
            if matches!(operation, CaptureOffsets::Begin | CaptureOffsets::End) {
                return Ok(Value::NIL);
            }
            (Value::NIL, Value::NIL)
        } else {
            let (begin, end) = (begin as usize, end as usize);
            let (begin, end) = match operation {
                CaptureOffsets::Begin => return Ok(Value::from_nonnegative_fixnum(byte_character_index(subject, begin))),
                CaptureOffsets::End => return Ok(Value::from_nonnegative_fixnum(byte_character_index(subject, end))),
                CaptureOffsets::Characters => byte_character_span(subject, begin, end),
                CaptureOffsets::Bytes => (begin, end),
            };
            (Value::from_nonnegative_fixnum(begin), Value::from_nonnegative_fixnum(end))
        };
        let (_, array) = ArrayHandle::create(2, native_exception)?;
        append_capture_value(array, left, native_exception)?;
        append_capture_value(array, right, native_exception)?;
        Ok(array)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The caller keeps MatchData and the key live through coercion and allocation
/// and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_extract(
    env: *mut c_void, matched: *const c_void, key: Value, length_only: bool,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let index = required_capture_index(env, matched, key, native_exception)?;
        if !length_only {
            return capture(matched, index, native_exception);
        }
        let mut end = 0;
        let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
        if begin < 0 {
            return Ok(Value::NIL);
        }
        let subject = unsafe { nat_rust_match_subject(matched) };
        Ok(Value::from_nonnegative_fixnum(byte_span_character_count(subject, begin as usize, end as usize)))
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The native caller supplies live MatchData and writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_surrounding(
    matched: *const c_void, after: bool, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = surrounding_capture(matched, after, native_exception);
    unsafe { write_value_outcome(result, payload) }
}

pub(crate) fn surrounding_capture(
    matched: *const c_void, after: bool, native_exception: *mut c_void,
) -> RubyResult<Value> {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, 0, &mut end) };
    if begin < 0 {
        return Ok(Value::NIL);
    }
    let subject = unsafe { nat_rust_match_subject(matched) };
    let (start, length) = if after {
        let start = end as usize;
        let size = unsafe { crate::string_object::string_length_at(subject) };
        (start, size.wrapping_sub(start))
    } else {
        (0, begin as usize)
    };
    copy_string_span(subject, start, length, native_exception)
}

/// # Safety
///
/// The caller keeps MatchData live and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture(
    matched: *const c_void, index: i64, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let length = unsafe { nat_rust_match_capture_count(matched) };
    let result = single_capture(matched, length, index, native_exception);
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The caller keeps MatchData live and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture_array(
    matched: *const c_void, start: usize, native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let count = unsafe { nat_rust_match_capture_count(matched) }.saturating_sub(start);
    unsafe { write_value_outcome(capture_array(matched, start, count, native_exception), payload) }
}

/// # Safety
///
/// MatchData, the environment and arguments must remain live across coercion
/// and allocation. The outcome slots must be writable.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_capture_ref(
    env: *mut c_void, matched: *const c_void, index: Value, count: Value,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let length = unsafe { nat_rust_match_capture_count(matched) };
        if !count.is_nil() {
            let index = coerce_string_index(env, index, native_exception)?;
            let count = coerce_string_index(env, count, native_exception)?;
            let Some(start) = slice_start(length, index).filter(|_| count >= 0) else { return Ok(Value::NIL) };
            return capture_array(matched, start, (count as usize).min(length.wrapping_sub(start)), native_exception);
        }

        if let Some(range) = range_endpoints(index) {
            let Some((start, width)) = capture_range(env, length, range, native_exception)?.filter(|&(start, _)| start <= length) else {
                return Ok(Value::NIL);
            };
            return capture_array(matched, start, width.min(length.wrapping_sub(start)), native_exception);
        }
        capture_key(env, matched, length, index, native_exception)
    })();
    unsafe { write_value_outcome(result, payload) }
}

/// # Safety
///
/// The caller keeps the MatchData and argument frame live through coercion
/// and allocation and supplies writable outcome slots.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_values_at(
    env: *mut c_void, matched: *const c_void, args: *const c_void, count: usize,
    native_exception: *mut c_void, payload: *mut u64,
) -> Status {
    let result = (|| {
        let length = unsafe { nat_rust_match_capture_count(matched) };
        let (destination, array) = ArrayHandle::create(count, native_exception)?;
        let context = unsafe { Block::new(env, null_mut(), native_exception) };
        let mut arg = 0;
        while arg < count {
            let key = unsafe { nat_rust_argument_value(args, arg) };
            if let Some(range) = range_endpoints(key) {
                let mut detail = 0;
                let Some((start, width)) = capture_range(env, length, range, native_exception)? else {
                    let status = unsafe { crate::array_object::array_values_range_error(env, args, arg, native_exception, &mut detail) };
                    return read_outcome(status, detail).map(|_| array);
                };
                let size = destination.len().saturating_add(width);
                if size > MAX_CAPACITY {
                    let status = unsafe { match_values_size_error(env, size, native_exception, &mut detail) };
                    return read_outcome(status, detail).map(|_| array);
                }
                let available = width.min(length.saturating_sub(start));
                append_captures(array, matched, start, available, native_exception)?;
                if available < width {
                    destination.store(&context, size.wrapping_sub(1), Value::NIL)?;
                }
            } else {
                let value = capture_key(env, matched, length, key, native_exception)?;
                append_capture_value(array, value, native_exception)?;
            }
            arg = arg.wrapping_add(1);
        }
        Ok(array)
    })();
    unsafe { write_value_outcome(result, payload) }
}

fn match_pointer(matched: Value) -> *const c_void {
    matched.to_bits() as *const c_void
}

fn match_outcome(call: impl FnOnce(*mut u64) -> Status) -> RubyResult<Value> {
    let mut detail = 0;
    let status = call(&mut detail);
    crate::read_value_outcome(status, detail)
}

fn offsets(env: *mut c_void, matched: Value, key: Value, operation: CaptureOffsets, ne: *mut c_void) -> RubyResult<Value> {
    match_outcome(|payload| unsafe { nat_rust_match_capture_offsets(env, match_pointer(matched), key, operation, ne, payload) })
}

fn captures_from(matched: Value, start: usize, ne: *mut c_void) -> RubyResult<Value> {
    match_outcome(|payload| unsafe { nat_rust_match_capture_array(match_pointer(matched), start, ne, payload) })
}

crate::rust_method::rust_method!(nat_rust_match_data_eq, |_, matched, args, _, _, _| {
    extern "C" {
    }
    let other = args.get(0);
    Ok(Value::from_bool(
        unsafe { crate::object::is_match_data(other) } && unsafe { nat_rust_match_equal(match_pointer(matched), match_pointer(other)) },
    ))
});
crate::rust_method::rust_method!(nat_rust_match_data_begin, |env, matched, args, _, _, ne| offsets(env, matched, args.get(0), CaptureOffsets::Begin, ne));
crate::rust_method::rust_method!(nat_rust_match_data_end, |env, matched, args, _, _, ne| offsets(env, matched, args.get(0), CaptureOffsets::End, ne));
crate::rust_method::rust_method!(nat_rust_match_data_offset, |env, matched, args, _, _, ne| offsets(env, matched, args.get(0), CaptureOffsets::Characters, ne));
crate::rust_method::rust_method!(nat_rust_match_data_byteoffset, |env, matched, args, _, _, ne| offsets(env, matched, args.get(0), CaptureOffsets::Bytes, ne));
crate::rust_method::rust_method!(nat_rust_match_data_captures, |_, matched, _, _, _, ne| captures_from(matched, 1, ne));
crate::rust_method::rust_method!(nat_rust_match_data_to_a, |_, matched, _, _, _, ne| captures_from(matched, 0, ne));
crate::rust_method::rust_method!(nat_rust_match_data_deconstruct_keys, |env, matched, args, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_named_hash(env, match_pointer(matched), args.get(0), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_named_captures, |env, matched, _, keywords, _, ne| {
    let symbolize = keywords.get(0).is_some_and(|value| value.is_truthy());
    match_outcome(|payload| unsafe { nat_rust_match_named_hash(env, match_pointer(matched), Value::NIL, symbolize, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_hash, |env, matched, _, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_hash(env, match_pointer(matched), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_inspect, |env, matched, _, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_inspect(env, match_pointer(matched), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_match, |env, matched, args, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_extract(env, match_pointer(matched), args.get(0), false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_match_length, |env, matched, args, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_extract(env, match_pointer(matched), args.get(0), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_names, |env, matched, _, _, _, ne| {
    let regexp = unsafe { nat_rust_match_regexp(match_pointer(matched)) };
    if regexp.is_nil() {
        return crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array);
    }
    crate::send_with_arguments(env, regexp, c"names", &[], ne)
});
crate::rust_method::rust_method!(nat_rust_match_data_post_match, |_, matched, _, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_surrounding(match_pointer(matched), true, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_pre_match, |_, matched, _, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_surrounding(match_pointer(matched), false, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_regexp_method, |_, matched, _, _, _, _| Ok(unsafe { nat_rust_match_regexp(match_pointer(matched)) }));
crate::rust_method::rust_method!(nat_rust_match_data_size, |_, matched, _, _, _, _| {
    Ok(Value::from_fixnum(unsafe { nat_rust_match_capture_count(match_pointer(matched)) } as i64))
});
crate::rust_method::rust_method!(nat_rust_match_data_string_method, |_, matched, _, _, _, _| {
    Ok(Value::from_bits(unsafe { nat_rust_match_subject(match_pointer(matched)) } as u64))
});
crate::rust_method::rust_method!(nat_rust_match_data_to_s, |_, matched, _, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_capture(match_pointer(matched), 0, ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_values_at, |env, matched, args, _, _, ne| {
    match_outcome(|payload| unsafe { nat_rust_match_values_at(env, match_pointer(matched), args.frame(), args.len(), ne, payload) })
});
crate::rust_method::rust_method!(nat_rust_match_data_ref, |env, matched, args, _, _, ne| {
    let count = if args.len() > 1 { args.get(1) } else { Value::NIL };
    match_outcome(|payload| unsafe { nat_rust_match_capture_ref(env, match_pointer(matched), args.get(0), count, ne, payload) })
});

unsafe fn match_capture_bounds_error(env: *mut c_void, index: i64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"IndexError", &[Part::Text(b"index "), Part::Integer(index), Part::Text(b" out of matches")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn match_named_type_error(env: *mut c_void, value: Value, symbol: bool, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let expected: &[u8] = if symbol { b" (expected Symbol)" } else { b" (expected Array)" };
        raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(value), Part::Text(expected)], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn match_values_size_error(env: *mut c_void, size: usize, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"IndexError", &[Part::Text(b"index "), Part::Unsigned(size as u64), Part::Text(b" too big")], native_exception);
    unsafe { crate::write_value_outcome(outcome, payload) }
}

unsafe fn match_capture_index_error(env: *mut c_void, index: i64, native_exception: *mut c_void, payload: *mut u64) -> Status {
    use crate::errors::{raise, Part};
    let outcome = {
        let direction: &[u8] = if index < 0 { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" };
        raise(env, c"RangeError", &[Part::Text(b"integer "), Part::Integer(index), Part::Text(direction)], native_exception)
    };
    unsafe { crate::write_value_outcome(outcome, payload) }
}
