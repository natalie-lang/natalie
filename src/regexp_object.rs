use crate::{
    env::nat_rust_env_set_last_match, nat_rust_visit_cell, read_outcome, read_value_outcome,
    string_object::{coerce_string_index, regexp_start_byte}, write_outcome, write_value_outcome,
    Block, RubyResult, Status, Value,
};
use core::ffi::{c_int, c_void};
use core::ptr::null_mut;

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
