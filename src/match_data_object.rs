use crate::object::Gc;
use crate::{
    args::nat_rust_argument_value, ArrayObject,
    array_storage::{range_width, resolve_index, MAX_CAPACITY},
    hash_object::{create_hash, store_entry},
    regexp_object::capture_labels,
    append_hash, box_hash, nat_rust_visit_cell, read_outcome, read_value_outcome,
    nat_rust_string_append_parts, nat_rust_string_create,
    string_object::{byte_character_index, byte_character_span, byte_span_character_count, coerce_string_index, copy_string_span, range_endpoints},
    Block, RubyResult, Status, Value,
};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::null_mut;

// The state owns the region.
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

#[repr(C)]
struct MatchDataObject {
    base: crate::object::RObject,
    state: MatchDataState,
}

const _: () = assert!(core::mem::offset_of!(MatchDataObject, state) == 48);
const _: () = assert!(core::mem::size_of::<MatchDataObject>() == 48 + core::mem::size_of::<MatchDataState>());
const MATCH_DATA: c_int = 22;

unsafe impl crate::object::ObjectType for MatchDataObject {
    const TYPE: c_int = MATCH_DATA;
}

// The state of a MatchData, or None for anything else.
fn match_state<'a>(matched: *const c_void) -> Option<&'a MatchDataState> {
    let matched = Gc::<MatchDataObject>::from_value(Value::from_bits(matched as u64))?;
    Some(unsafe { &*core::ptr::addr_of!((*matched.as_ptr()).state) })
}

fn state_of(matched: *const c_void) -> *mut MatchDataState {
    matched.cast::<u8>().wrapping_add(core::mem::offset_of!(MatchDataObject, state)).cast_mut().cast()
}

fn allocate_match_data(klass: *mut c_void, state: MatchDataState) -> RubyResult<Value> {
    let cell = match crate::object::allocate_object(klass, MATCH_DATA, core::mem::size_of::<MatchDataObject>()) {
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
pub(crate) fn construct_match_data(klass: Value) -> RubyResult<Value> {
    let state = MatchDataState { region: null_mut(), subject: null_mut(), regexp: null_mut() };
    allocate_match_data(klass.to_bits() as *mut c_void, state)
}

/// A new MatchData that takes ownership of `region`. The subject is a frozen
/// string the caller won't change.
///
/// # Safety
///
/// The region, subject, and regexp must be live.
pub(crate) unsafe fn nat_rust_new_match_data(
    region: *mut c_void, subject: *mut c_void, regexp: *mut c_void) -> RubyResult<Value> {
    let klass = unsafe { crate::object::nat_rust_builtin_class(crate::object::BuiltinClass::MatchData) };
    let state = MatchDataState { region: region.cast(), subject, regexp };
    allocate_match_data(klass, state)
}

/// A copy of a MatchData with its own region, for dup and clone.
///
/// # Safety
///
/// `source` must be a live MatchData.
pub(crate) unsafe fn copy_match_data(env: *mut c_void, source: Value) -> RubyResult<Value> {
    let outcome = (|| {
        let original = unsafe { &*state_of(match_pointer(source)) };
        let mut region = null_mut();
        if !original.region.is_null() {
            region = unsafe { nat_rust_copy_match_region(original.region.cast()) };
            if region.is_null() {
                return crate::errors::raise(env, c"NoMemoryError", &[crate::errors::Part::Text(b"failed to allocate memory")]);
            }
        }
        let state = MatchDataState { region: region.cast(), subject: original.subject, regexp: original.regexp };
        let copy = allocate_match_data(core::ptr::null_mut(), state)?;
        unsafe {
            crate::object::nat_rust_copy_object_data(
                crate::object::object_header(copy.to_bits() as *const c_void),
                crate::object::object_header(source.to_bits() as *const c_void),
            )
        };
        Ok(copy)
    })();
    outcome
}

pub(crate) unsafe fn drop_payload(object: *mut c_void) {
    let state = unsafe { &mut *state_of(object) };
    if !state.region.is_null() {
        unsafe { onig_region_free(state.region.cast(), 1) };
        state.region = null_mut();
    }
}

pub(crate) unsafe fn trace_payload(object: *const c_void, visitor: *mut c_void, payload: *mut u64) -> Status {
    let state = unsafe { &*state_of(object) };
    let children = [state.subject, state.regexp];
    let mut index = 0;
    while let Some(&child) = children.get(index) {
        if !child.is_null() {
            let status = unsafe { nat_rust_visit_cell(visitor, child, payload) };
            if !matches!(status, Status::Ok) {
                return status;
            }
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

/// The number of captures, or 0 for anything but a matched MatchData.
pub(crate) fn nat_rust_match_capture_count(matched: *const c_void) -> usize {
    let region = match_state(matched).map_or(core::ptr::null_mut(), |state| state.region);
    if region.is_null() { 0 } else { unsafe { (*region).num_regs as usize } }
}

/// The matched String, or null.
pub(crate) fn nat_rust_match_subject(matched: *const c_void) -> *mut c_void {
    match_state(matched).map_or(core::ptr::null_mut(), |state| state.subject)
}

// The byte offsets of a capture, or -1 for both when the index is past the
// last group.
unsafe fn nat_rust_match_capture_span(matched: *const c_void, index: usize, end: *mut isize) -> isize {
    if index >= nat_rust_match_capture_count(matched) {
        unsafe { end.write(-1) };
        return -1;
    }
    let region = unsafe { &*(*state_of(matched)).region };
    unsafe {
        end.write(region.end.wrapping_add(index).read());
        region.beg.wrapping_add(index).read()
    }
}

fn nat_rust_match_regexp(matched: *const c_void) -> Value {
    let regexp = match_state(matched).map_or(core::ptr::null_mut(), |state| state.regexp);
    if regexp.is_null() { Value::NIL } else { Value::from_bits(regexp as u64) }
}

/// The capture at `index`, as `$~[index]` reads it.
pub(crate) fn match_group(matched: Value, index: i64) -> RubyResult<Value> {
    let pointer = match_pointer(matched);
    single_capture(pointer, nat_rust_match_capture_count(pointer), index)
}

pub(crate) fn match_group_count(matched: Value) -> usize {
    nat_rust_match_capture_count(match_pointer(matched))
}

/// The byte span of the whole match.
pub(crate) fn match_byte_span(matched: Value) -> (usize, usize) {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(match_pointer(matched), 0, &mut end) };
    (begin as usize, end as usize)
}

/// What String#scan yields for a match: its captures, or the whole match
/// when there are none.
pub(crate) fn scan_result(matched: Value) -> RubyResult<Value> {
    let pointer = match_pointer(matched);
    let count = nat_rust_match_capture_count(pointer);
    if count > 1 {
        return capture_array(pointer, 1, count.wrapping_sub(1));
    }
    single_capture(pointer, count, 0)
}

extern "C" {
    fn onig_region_free(region: *mut c_void, free_self: c_int);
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

unsafe fn nat_rust_match_hash_inputs(env: *mut c_void, matched: *const c_void, regexp_digest: *mut i64) -> RubyResult<u64> {
    let state = unsafe { &*state_of(matched) };
    let outcome = (|| {
        let digest = if state.regexp.is_null() { 0 } else { crate::regexp_object::regexp_digest(env, state.regexp)? };
        unsafe { regexp_digest.write(digest) };
        if state.subject.is_null() {
            return Ok(0);
        }
        let subject = state.subject;
        Ok(u64::from(crate::kernel_module::djb2(crate::string_object::string_bytes_address(subject), crate::string_object::string_length_at(subject))))
    })();
    outcome
}

fn nat_rust_match_append_capture_number(output: Value, number: usize) -> RubyResult<u64> {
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
    let outcome = crate::string_object::append_bytes(output.to_bits() as *mut c_void, digits.as_ptr().wrapping_add(start), count).map(|_| 0);
    outcome
}

fn nat_rust_match_append_inspected(env: *mut c_void, output: Value, value: Value) -> RubyResult<u64> {
    let outcome = crate::send_with_arguments(env, value, c"inspect", &[])
        .and_then(|inspected| crate::send_with_arguments(env, output, c"<<", &[inspected]))
        .map(|_| 0);
    outcome
}

pub(crate) fn nat_rust_match_named_count(matched: *const c_void) -> usize {
    let regexp = match_state(matched).map_or(core::ptr::null_mut(), |state| state.regexp);
    if regexp.is_null() {
        return 0;
    }
    unsafe { onig_number_of_names(crate::regexp_object::regexp_engine(regexp)) as usize }
}

unsafe fn nat_rust_match_list_names(env: *mut c_void, matched: *const c_void) -> RubyResult<Value> {
    let regexp = unsafe { (*state_of(matched)).regexp };
    let outcome = if regexp.is_null() {
        Gc::<ArrayObject>::create(0).map(|(_, array)| array)
    } else {
        crate::regexp_object::regexp_names(env, regexp)
    };
    outcome
}

unsafe fn nat_rust_match_key_at(keys: Value, index: usize, value: *mut Value) -> bool {
    match Gc::<ArrayObject>::from_value(keys).and_then(|array| array.get(index)) {
        Some(key) => {
            unsafe { value.write(key) };
            true
        }
        None => false,
    }
}

fn nat_rust_match_symbolize_key(env: *mut c_void, key: Value) -> RubyResult<Value> {
    crate::send_with_arguments(env, key, c"to_sym", &[])
}

// The group number for a capture name, or u64::MAX when there's no such
// group and missing_ok is set.
unsafe fn nat_rust_lookup_capture_name(env: *mut c_void, matched: *const c_void, name: Value, missing_ok: bool) -> RubyResult<u64> {
    let outcome = (|| {
        let kind = crate::object::type_of(name);
        let (bytes, length) = if kind == crate::object::STRING {
            let pointer = name.to_bits() as *mut c_void;
            (crate::string_object::string_bytes_address(pointer), crate::string_object::string_length_at(pointer))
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
                return crate::errors::raise(env, c"IndexError", &[Part::Text(b"undefined group name reference: "), Part::Bytes(bytes, length)]);
            }
            return Ok(u64::MAX);
        }
        Ok(index as u64)
    })();
    outcome
}

fn append_inspect_part(
    output: Value, prefix: *const c_char, label: Value, suffix: *const c_char, ) -> RubyResult<()> {
    let mut detail = 0;
    let status = unsafe { nat_rust_string_append_parts(output, prefix, label, suffix, &mut detail) };
    read_outcome(status, detail).map(|_| ())
}

/// # Safety
///
/// The environment and MatchData remain live across callbacks and allocations.
unsafe fn nat_rust_match_inspect(
    env: *mut c_void, matched: *const c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let mut detail = 0;
        let count = nat_rust_match_capture_count(matched);
        let regexp = nat_rust_match_regexp(matched);
        let labels = capture_labels(env, regexp, count)?;
        let status = unsafe { nat_rust_string_create(c"#<MatchData".as_ptr(), false, &mut detail) };
        let output = read_value_outcome(status, detail)?;
        let none = core::ptr::null();
        let mut index = 0;
        while index < count {
            append_inspect_part(output, c" ".as_ptr(), Value::NIL, none)?;
            if index > 0 {
                let mut label = Value::NIL;
                if !labels.is_nil() {
                    unsafe { nat_rust_match_key_at(labels, index, &mut label) };
                }
                if label.is_nil() {
                    nat_rust_match_append_capture_number(output, index)?;
                }
                append_inspect_part(output, none, label, c":".as_ptr())?;
            }
            let value = capture(matched, index)?;
            nat_rust_match_append_inspected(env, output, value)?;
            index = index.wrapping_add(1);
        }
        append_inspect_part(output, c">".as_ptr(), Value::NIL, none)?;
        Ok(output)
    })();
    outcome
}

/// # Safety
///
/// Both pointers refer to live MatchData objects.
#[no_mangle]
unsafe extern "C" fn nat_rust_match_equal(left: *const c_void, right: *const c_void) -> bool {
    if left == right {
        return true;
    }
    let count = nat_rust_match_capture_count(left);
    if count != nat_rust_match_capture_count(right) || !unsafe { nat_rust_match_inputs_equal(left, right) } {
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
unsafe fn nat_rust_match_hash(
    env: *mut c_void, matched: *const c_void) -> RubyResult<Value> {
    let outcome = (|| {
        let mut regexp_digest = 0;
        let subject_digest = unsafe { nat_rust_match_hash_inputs(env, matched, &mut regexp_digest) }? as i64;
        let count = nat_rust_match_capture_count(matched);
        let mut digest = append_hash(append_hash(subject_digest, regexp_digest), count as i64);
        let mut index = 0;
        while index < count {
            let mut end = 0;
            let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
            digest = append_hash(append_hash(digest, begin as i64), end as i64);
            index = index.wrapping_add(1);
        }
        box_hash(digest)
    })();
    outcome
}

fn capture_span(matched: *const c_void, index: usize) -> Option<(usize, usize)> {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
    (begin >= 0).then(|| (begin as usize, end.max(begin).wrapping_sub(begin) as usize))
}

pub(crate) fn capture(matched: *const c_void, index: usize) -> RubyResult<Value> {
    let Some((start, length)) = capture_span(matched, index) else { return Ok(Value::NIL) };
    let subject = nat_rust_match_subject(matched);
    copy_string_span(subject, start, length)
}

pub(crate) fn last_capture(matched: *const c_void) -> RubyResult<Value> {
    let mut index = nat_rust_match_capture_count(matched);
    while index > 1 {
        index = index.wrapping_sub(1);
        let found = capture(matched, index)?;
        if !found.is_nil() {
            return Ok(found);
        }
    }
    Ok(Value::NIL)
}

pub(crate) fn first_capture_begin(matched: *const c_void) -> Value {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, 0, &mut end) };
    let subject = nat_rust_match_subject(matched);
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
    matched: *const c_void, length: usize, index: i64, ) -> RubyResult<Value> {
    match single_capture_index(length, index) {
        Some(index) => capture(matched, index),
        None => Ok(Value::NIL),
    }
}

fn append_capture_value(array: Value, value: Value) -> RubyResult<()> {
    crate::array_object::collect_array_element(array, value);
    Ok(())
}

fn append_captures(
    array: Value, matched: *const c_void, start: usize, count: usize, ) -> RubyResult<()> {
    let end = start.wrapping_add(count);
    let mut index = start;
    while index < end {
        let value = capture(matched, index)?;
        append_capture_value(array, value)?;
        index = index.wrapping_add(1);
    }
    Ok(())
}

fn capture_array(
    matched: *const c_void, start: usize, count: usize, ) -> RubyResult<Value> {
    let (_, array) = Gc::<ArrayObject>::create(count)?;
    append_captures(array, matched, start, count)?;
    Ok(array)
}

fn slice_start(length: usize, index: i64) -> Option<usize> {
    if index == length as i64 { Some(length) } else { resolve_index(length, index) }
}

fn capture_index(
    env: *mut c_void, matched: *const c_void, key: Value, ) -> RubyResult<i64> {
    let named = unsafe { nat_rust_lookup_capture_name(env, matched, key, false) }?;
    if named != u64::MAX {
        return Ok(named as i64);
    }
    let index = coerce_string_index(env, key)?;
    if i32::try_from(index).is_err() {
        match_capture_index_error(env, index)?;
    }
    Ok(index)
}

fn capture_key(
    env: *mut c_void, matched: *const c_void, length: usize, key: Value, ) -> RubyResult<Value> {
    single_capture(matched, length, capture_index(env, matched, key)?)
}

pub(crate) fn lookup_capture(
    env: *mut c_void, matched: Value, key: Value, ) -> RubyResult<Value> {
    let matched = matched.to_bits() as *const c_void;
    let length = nat_rust_match_capture_count(matched);
    capture_key(env, matched, length, key)
}

pub(crate) enum CaptureSpan {
    Matched(usize, usize),
    OutOfBounds(i64),
    Unmatched(usize),
}

pub(crate) fn lookup_capture_span(
    env: *mut c_void, matched: Value, key: Option<Value>, ) -> RubyResult<CaptureSpan> {
    let matched = matched.to_bits() as *const c_void;
    let index = if let Some(key) = key {
        let length = nat_rust_match_capture_count(matched);
        let key = capture_index(env, matched, key)?;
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
    env: *mut c_void, matched: *const c_void, key: Value, ) -> RubyResult<usize> {
    let index = capture_index(env, matched, key)?;
    if index < 0 || index as usize >= nat_rust_match_capture_count(matched) {
        match_capture_bounds_error(env, index)?;
    }
    Ok(index as usize)
}

fn capture_range(
    env: *mut c_void, length: usize, (begin, end, exclude_end): (Value, Value, bool),
    ) -> RubyResult<Option<(usize, usize)>> {
    let first = if begin.is_nil() { 0 } else { coerce_string_index(env, begin)? };
    let last = if end.is_nil() { -1 } else { coerce_string_index(env, end)? };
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
/// across name lookup and allocation.
unsafe fn nat_rust_match_named_hash(
    env: *mut c_void, matched: *const c_void, keys: Value, symbolize: bool) -> RubyResult<Value> {
    let result = (|| {
        let requested = !keys.is_nil();
        let named_count = nat_rust_match_named_count(matched);
        let count = if requested {
            let Some(array) = Gc::<ArrayObject>::from_value(keys) else {
                return match_named_type_error(env, keys, false);
            };
            array.len()
        } else {
            named_count
        };
        let hash = create_hash()?;
        if count == 0 || count > named_count {
            return Ok(hash);
        }
        let keys = if requested {
            keys
        } else {
            unsafe { nat_rust_match_list_names(env, matched) }?
        };
        let mut index = 0;
        let mut name = Value::NIL;
        while index < count && unsafe { nat_rust_match_key_at(keys, index, &mut name) } {
            if requested && !crate::object::is_symbol(name) {
                return match_named_type_error(env, name, true);
            }
            let capture_index = unsafe { nat_rust_lookup_capture_name(env, matched, name, requested) }?;
            if capture_index == u64::MAX {
                break;
            }
            let key = if symbolize && !requested {
                nat_rust_match_symbolize_key(env, name)?
            } else {
                name
            };
            let value = capture(matched, capture_index as usize)?;
            store_entry(env, hash, key, value)?;
            index = index.wrapping_add(1);
        }
        Ok(hash)
    })();
    result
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
unsafe fn nat_rust_match_capture_offsets(
    env: *mut c_void, matched: *const c_void, key: Value, operation: CaptureOffsets) -> RubyResult<Value> {
    let result = (|| {
        let index = required_capture_index(env, matched, key)?;
        let mut end = 0;
        let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
        let subject = nat_rust_match_subject(matched);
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
        let (_, array) = Gc::<ArrayObject>::create(2)?;
        append_capture_value(array, left)?;
        append_capture_value(array, right)?;
        Ok(array)
    })();
    result
}

/// # Safety
///
/// The caller keeps MatchData and the key live through coercion and allocation.
unsafe fn nat_rust_match_extract(
    env: *mut c_void, matched: *const c_void, key: Value, length_only: bool) -> RubyResult<Value> {
    let result = (|| {
        let index = required_capture_index(env, matched, key)?;
        if !length_only {
            return capture(matched, index);
        }
        let mut end = 0;
        let begin = unsafe { nat_rust_match_capture_span(matched, index, &mut end) };
        if begin < 0 {
            return Ok(Value::NIL);
        }
        let subject = nat_rust_match_subject(matched);
        Ok(Value::from_nonnegative_fixnum(byte_span_character_count(subject, begin as usize, end as usize)))
    })();
    result
}

fn nat_rust_match_surrounding(
    matched: *const c_void, after: bool) -> RubyResult<Value> {
    let result = surrounding_capture(matched, after);
    result
}

pub(crate) fn surrounding_capture(
    matched: *const c_void, after: bool, ) -> RubyResult<Value> {
    let mut end = 0;
    let begin = unsafe { nat_rust_match_capture_span(matched, 0, &mut end) };
    if begin < 0 {
        return Ok(Value::NIL);
    }
    let subject = nat_rust_match_subject(matched);
    let (start, length) = if after {
        let start = end as usize;
        let size = crate::string_object::string_length_at(subject);
        (start, size.wrapping_sub(start))
    } else {
        (0, begin as usize)
    };
    copy_string_span(subject, start, length)
}

/// # Safety
///
/// The caller keeps MatchData live.
unsafe fn nat_rust_match_capture(
    matched: *const c_void, index: i64) -> RubyResult<Value> {
    let length = nat_rust_match_capture_count(matched);
    let result = single_capture(matched, length, index);
    result
}

/// # Safety
///
/// The caller keeps MatchData live.
unsafe fn nat_rust_match_capture_array(
    matched: *const c_void, start: usize) -> RubyResult<Value> {
    let count = nat_rust_match_capture_count(matched).saturating_sub(start);
    capture_array(matched, start, count)
}

/// # Safety
///
/// MatchData, the environment and arguments must remain live across coercion
/// and allocation.
unsafe fn nat_rust_match_capture_ref(
    env: *mut c_void, matched: *const c_void, index: Value, count: Value) -> RubyResult<Value> {
    let result = (|| {
        let length = nat_rust_match_capture_count(matched);
        if !count.is_nil() {
            let index = coerce_string_index(env, index)?;
            let count = coerce_string_index(env, count)?;
            let Some(start) = slice_start(length, index).filter(|_| count >= 0) else { return Ok(Value::NIL) };
            return capture_array(matched, start, (count as usize).min(length.wrapping_sub(start)));
        }

        if let Some(range) = range_endpoints(index) {
            let Some((start, width)) = capture_range(env, length, range)?.filter(|&(start, _)| start <= length) else {
                return Ok(Value::NIL);
            };
            return capture_array(matched, start, width.min(length.wrapping_sub(start)));
        }
        capture_key(env, matched, length, index)
    })();
    result
}

/// # Safety
///
/// The caller keeps the MatchData and argument frame live through coercion and
/// allocation.
unsafe fn nat_rust_match_values_at(
    env: *mut c_void, matched: *const c_void, args: *const c_void, count: usize) -> RubyResult<Value> {
    let result = (|| {
        let length = nat_rust_match_capture_count(matched);
        let (destination, array) = Gc::<ArrayObject>::create(count)?;
        let context = unsafe { Block::new(env, null_mut()) };
        let mut arg = 0;
        while arg < count {
            let key = unsafe { nat_rust_argument_value(args, arg) };
            if let Some(range) = range_endpoints(key) {
                let Some((start, width)) = capture_range(env, length, range)? else {
                    return unsafe { crate::array_object::array_values_range_error(env, args, arg) };
                };
                let size = destination.len().saturating_add(width);
                if size > MAX_CAPACITY {
                    return match_values_size_error(env, size).map(|_| array);
                }
                let available = width.min(length.saturating_sub(start));
                append_captures(array, matched, start, available)?;
                if available < width {
                    destination.store(&context, size.wrapping_sub(1), Value::NIL)?;
                }
            } else {
                let value = capture_key(env, matched, length, key)?;
                append_capture_value(array, value)?;
            }
            arg = arg.wrapping_add(1);
        }
        Ok(array)
    })();
    result
}

fn match_pointer(matched: Value) -> *const c_void {
    matched.to_bits() as *const c_void
}

fn offsets(env: *mut c_void, matched: Value, key: Value, operation: CaptureOffsets) -> RubyResult<Value> {
    unsafe { nat_rust_match_capture_offsets(env, match_pointer(matched), key, operation) }
}

fn captures_from(matched: Value, start: usize) -> RubyResult<Value> {
    unsafe { nat_rust_match_capture_array(match_pointer(matched), start) }
}

crate::rust_method::rust_method!(nat_rust_match_data_eq, |_, matched, args, _, _| {
    let other = args.get(0);
    Ok(Value::from_bool(
        crate::object::is_match_data(other) && unsafe { nat_rust_match_equal(match_pointer(matched), match_pointer(other)) },
    ))
});
crate::rust_method::rust_method!(nat_rust_match_data_begin, |env, matched, args, _, _| offsets(env, matched, args.get(0), CaptureOffsets::Begin));
crate::rust_method::rust_method!(nat_rust_match_data_end, |env, matched, args, _, _| offsets(env, matched, args.get(0), CaptureOffsets::End));
crate::rust_method::rust_method!(nat_rust_match_data_offset, |env, matched, args, _, _| offsets(env, matched, args.get(0), CaptureOffsets::Characters));
crate::rust_method::rust_method!(nat_rust_match_data_byteoffset, |env, matched, args, _, _| offsets(env, matched, args.get(0), CaptureOffsets::Bytes));
crate::rust_method::rust_method!(nat_rust_match_data_captures, |_, matched, _, _, _| captures_from(matched, 1));
crate::rust_method::rust_method!(nat_rust_match_data_to_a, |_, matched, _, _, _| captures_from(matched, 0));
crate::rust_method::rust_method!(nat_rust_match_data_deconstruct_keys, |env, matched, args, _, _| {
    unsafe { nat_rust_match_named_hash(env, match_pointer(matched), args.get(0), true) }
});
crate::rust_method::rust_method!(nat_rust_match_data_named_captures, |env, matched, _, keywords, _| {
    let symbolize = keywords.get(0).is_some_and(|value| value.is_truthy());
    unsafe { nat_rust_match_named_hash(env, match_pointer(matched), Value::NIL, symbolize) }
});
crate::rust_method::rust_method!(nat_rust_match_data_hash, |env, matched, _, _, _| {
    unsafe { nat_rust_match_hash(env, match_pointer(matched)) }
});
crate::rust_method::rust_method!(nat_rust_match_data_inspect, |env, matched, _, _, _| {
    unsafe { nat_rust_match_inspect(env, match_pointer(matched)) }
});
crate::rust_method::rust_method!(nat_rust_match_data_match, |env, matched, args, _, _| {
    unsafe { nat_rust_match_extract(env, match_pointer(matched), args.get(0), false) }
});
crate::rust_method::rust_method!(nat_rust_match_data_match_length, |env, matched, args, _, _| {
    unsafe { nat_rust_match_extract(env, match_pointer(matched), args.get(0), true) }
});
crate::rust_method::rust_method!(nat_rust_match_data_names, |env, matched, _, _, _| {
    let regexp = nat_rust_match_regexp(match_pointer(matched));
    if regexp.is_nil() {
        return Gc::<ArrayObject>::create(0).map(|(_, array)| array);
    }
    crate::send_with_arguments(env, regexp, c"names", &[])
});
crate::rust_method::rust_method!(nat_rust_match_data_post_match, |_, matched, _, _, _| {
    nat_rust_match_surrounding(match_pointer(matched), true)
});
crate::rust_method::rust_method!(nat_rust_match_data_pre_match, |_, matched, _, _, _| {
    nat_rust_match_surrounding(match_pointer(matched), false)
});
crate::rust_method::rust_method!(nat_rust_match_data_regexp_method, |_, matched, _, _, _| Ok(nat_rust_match_regexp(match_pointer(matched))));
crate::rust_method::rust_method!(nat_rust_match_data_size, |_, matched, _, _, _| {
    Ok(Value::from_fixnum(nat_rust_match_capture_count(match_pointer(matched)) as i64))
});
crate::rust_method::rust_method!(nat_rust_match_data_string_method, |_, matched, _, _, _| {
    Ok(Value::from_bits(nat_rust_match_subject(match_pointer(matched)) as u64))
});
crate::rust_method::rust_method!(nat_rust_match_data_to_s, |_, matched, _, _, _| {
    unsafe { nat_rust_match_capture(match_pointer(matched), 0) }
});
crate::rust_method::rust_method!(nat_rust_match_data_values_at, |env, matched, args, _, _| {
    unsafe { nat_rust_match_values_at(env, match_pointer(matched), args.frame(), args.len()) }
});
crate::rust_method::rust_method!(nat_rust_match_data_ref, |env, matched, args, _, _| {
    let count = if args.len() > 1 { args.get(1) } else { Value::NIL };
    unsafe { nat_rust_match_capture_ref(env, match_pointer(matched), args.get(0), count) }
});

fn match_capture_bounds_error(env: *mut c_void, index: i64) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"IndexError", &[Part::Text(b"index "), Part::Integer(index), Part::Text(b" out of matches")]);
    outcome
}

fn match_named_type_error(env: *mut c_void, value: Value, symbol: bool) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let expected: &[u8] = if symbol { b" (expected Symbol)" } else { b" (expected Array)" };
        raise(env, c"TypeError", &[Part::Text(b"wrong argument type "), Part::ClassOf(value), Part::Text(expected)])
    };
    outcome
}

fn match_values_size_error(env: *mut c_void, size: usize) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = raise(env, c"IndexError", &[Part::Text(b"index "), Part::Unsigned(size as u64), Part::Text(b" too big")]);
    outcome
}

fn match_capture_index_error(env: *mut c_void, index: i64) -> RubyResult<Value> {
    use crate::errors::{raise, Part};
    let outcome = {
        let direction: &[u8] = if index < 0 { b" too small to convert to 'int'" } else { b" too big to convert to 'int'" };
        raise(env, c"RangeError", &[Part::Text(b"integer "), Part::Integer(index), Part::Text(direction)])
    };
    outcome
}
