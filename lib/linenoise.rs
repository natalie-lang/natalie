#![no_std]

// Bindings for the vendored linenoise library (lib/linenoise/linenoise.c).
//
// linenoise calls the completion, hints, and highlight callbacks only while
// `linenoise()` is reading a line, so `readline` keeps the Ruby procs and its
// env in `ACTIVE` for that call. A Ruby error in a callback is kept there
// rather than unwinding through linenoise's C frames; later callbacks do
// nothing, and `readline` raises it once linenoise returns.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    array_get, array_length, integer_argument, integer_error, new_array, send_with_arguments, string_argument, string_bytes,
    utf8_string, CallArgs, RubyExit, RubyResult, Value,
};

#[repr(C)]
struct Completions {
    _private: [u8; 0],
}

type CompletionCallback = unsafe extern "C" fn(*const c_char, *mut Completions);
type HintsCallback = unsafe extern "C" fn(*const c_char, *mut c_int, *mut c_int) -> *mut c_char;
type FreeHintsCallback = unsafe extern "C" fn(*mut c_void);
type HighlightCallback = unsafe extern "C" fn(*const c_char, *mut c_int) -> *const c_char;

extern "C" {
    fn linenoise(prompt: *const c_char) -> *mut c_char;
    fn linenoiseFree(pointer: *mut c_void);
    fn linenoiseSetCompletionCallback(callback: Option<CompletionCallback>);
    fn linenoiseSetHintsCallback(callback: Option<HintsCallback>);
    fn linenoiseSetFreeHintsCallback(callback: Option<FreeHintsCallback>);
    fn linenoiseSetHighlightCallback(callback: Option<HighlightCallback>);
    fn linenoiseAddCompletion(completions: *mut Completions, text: *const c_char);
    fn linenoiseHistoryAdd(line: *const c_char) -> c_int;
    fn linenoiseHistorySetMaxLen(length: c_int) -> c_int;
    fn linenoiseHistorySave(path: *const c_char) -> c_int;
    fn linenoiseHistoryLoad(path: *const c_char) -> c_int;
    fn linenoiseHistoryGet(history: *mut *mut *mut c_char) -> c_int;
    fn linenoiseHistoryFree();
    fn linenoiseClearScreen();
    fn linenoiseSetMultiLine(enabled: c_int);
    fn linenoiseGetMultiLine() -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
    fn memcpy(destination: *mut c_void, source: *const c_void, length: usize) -> *mut c_void;
    fn strlen(text: *const c_char) -> usize;
}

struct Active {
    env: *mut c_void,
    ne: *mut c_void,
    completion: Value,
    hints: Value,
    highlight: Value,
    error: Option<RubyExit>,
    highlighted: *mut c_char,
}

static mut ACTIVE: Active = Active {
    env: core::ptr::null_mut(),
    ne: core::ptr::null_mut(),
    completion: Value::NIL,
    hints: Value::NIL,
    highlight: Value::NIL,
    error: None,
    highlighted: core::ptr::null_mut(),
};

fn active() -> &'static mut Active {
    unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE) }
}

// A NUL-terminated malloc'd copy of a String, which the caller frees.
fn c_copy(string: Value) -> *mut c_char {
    let (bytes, length) = string_bytes(string);
    let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
    if !copy.is_null() {
        unsafe {
            memcpy(copy.cast(), bytes.cast(), length);
            *copy.add(length) = 0;
        }
    }
    copy.cast()
}

fn with_c_string<T>(env: *mut c_void, value: Value, ne: *mut c_void, body: impl FnOnce(*const c_char) -> T) -> RubyResult<T> {
    let string = string_argument(env, value, ne)?;
    let copy = c_copy(string);
    if copy.is_null() {
        return integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne);
    }
    let result = body(copy);
    unsafe { free(copy.cast()) };
    Ok(result)
}

fn text(text: *const c_char, ne: *mut c_void) -> RubyResult<Value> {
    utf8_string(text.cast(), unsafe { strlen(text) }, ne)
}

fn run_callback<T>(body: impl FnOnce(&Active) -> RubyResult<T>) -> Option<T> {
    let state = active();
    if state.error.is_some() || state.env.is_null() {
        return None;
    }
    match body(state) {
        Ok(value) => Some(value),
        Err(error) => {
            state.error = Some(error);
            None
        }
    }
}

unsafe extern "C" fn complete(buffer: *const c_char, completions: *mut Completions) {
    run_callback(|state| {
        let input = text(buffer, state.ne)?;
        let result = send_with_arguments(state.env, state.completion, c"call", &[input], state.ne)?;
        let Some(count) = array_length(result) else {
            return integer_error(state.env, c"TypeError", c"completion callback must return an Array", state.ne);
        };
        let mut index: usize = 0;
        while index < count {
            let completion = array_get(result, index).unwrap_or(Value::NIL);
            with_c_string(state.env, completion, state.ne, |completion| unsafe { linenoiseAddCompletion(completions, completion) })?;
            index = index.wrapping_add(1);
        }
        Ok(())
    });
}

unsafe extern "C" fn hint(buffer: *const c_char, color: *mut c_int, bold: *mut c_int) -> *mut c_char {
    run_callback(|state| {
        let input = text(buffer, state.ne)?;
        let result = send_with_arguments(state.env, state.hints, c"call", &[input], state.ne)?;
        if result.is_nil() {
            return Ok(core::ptr::null_mut());
        }
        let size = array_length(result).unwrap_or(0);
        if !(2..=3).contains(&size) {
            return integer_error(state.env, c"ArgumentError", c"hints callback must return an array of 2 or 3 elements", state.ne);
        }
        let hint = string_argument(state.env, array_get(result, 0).unwrap_or(Value::NIL), state.ne)?;
        let hint_color = integer_argument(state.env, array_get(result, 1).unwrap_or(Value::NIL), state.ne)?;
        unsafe {
            *color = hint_color as c_int;
            *bold = (size == 3 && array_get(result, 2).is_some_and(Value::is_truthy)) as c_int;
        }
        Ok(c_copy(hint))
    })
    .unwrap_or(core::ptr::null_mut())
}

unsafe extern "C" fn free_hint(hint: *mut c_void) {
    unsafe { free(hint) };
}

unsafe extern "C" fn highlight(buffer: *const c_char, length: *mut c_int) -> *const c_char {
    let highlighted = run_callback(|state| {
        let input = text(buffer, state.ne)?;
        let result = send_with_arguments(state.env, state.highlight, c"call", &[input], state.ne)?;
        Ok(c_copy(string_argument(state.env, result, state.ne)?))
    });
    let state = active();
    unsafe { free(state.highlighted.cast()) };
    state.highlighted = highlighted.unwrap_or(core::ptr::null_mut());
    if state.highlighted.is_null() {
        unsafe { *length = strlen(buffer) as c_int };
        return buffer;
    }
    unsafe { *length = strlen(state.highlighted) as c_int };
    state.highlighted
}

// [prompt, completion, hints, highlight]; each callback is a Proc or nil.
fn readline(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let (completion, hints, highlighter) = (args.get(1), args.get(2), args.get(3));
    let state = active();
    *state = Active { env, ne, completion, hints, highlight: highlighter, error: None, highlighted: core::ptr::null_mut() };
    unsafe {
        linenoiseSetCompletionCallback(if completion.is_nil() { None } else { Some(complete) });
        linenoiseSetHintsCallback(if hints.is_nil() { None } else { Some(hint) });
        linenoiseSetFreeHintsCallback(Some(free_hint));
        linenoiseSetHighlightCallback(if highlighter.is_nil() { None } else { Some(highlight) });
    }
    let line = with_c_string(env, args.get(0), ne, |prompt| unsafe { linenoise(prompt) });
    let state = active();
    unsafe { free(state.highlighted.cast()) };
    let error = state.error.take();
    *state = Active {
        env: core::ptr::null_mut(),
        ne: core::ptr::null_mut(),
        completion: Value::NIL,
        hints: Value::NIL,
        highlight: Value::NIL,
        error: None,
        highlighted: core::ptr::null_mut(),
    };
    let line = line?;
    let result = if line.is_null() { Ok(Value::NIL) } else { text(line, ne) };
    unsafe { linenoiseFree(line.cast()) };
    if let Some(error) = error {
        return Err(error);
    }
    result
}

fn add_history(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    with_c_string(env, args.get(0), ne, |line| unsafe { linenoiseHistoryAdd(line) })?;
    Ok(args.get(0))
}

fn history(env: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let mut entries: *mut *mut c_char = core::ptr::null_mut();
    let count = unsafe { linenoiseHistoryGet(&mut entries) };
    let result = new_array(&[], ne)?;
    let mut index: c_int = 0;
    while !entries.is_null() && index < count {
        let line = text(unsafe { *entries.add(index as usize) }, ne)?;
        send_with_arguments(env, result, c"<<", &[line], ne)?;
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn set_history(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let lines = args.get(0);
    let Some(count) = array_length(lines) else {
        return integer_error(env, c"TypeError", c"history must be an Array", ne);
    };
    unsafe { linenoiseHistoryFree() };
    let mut index: usize = 0;
    while index < count {
        with_c_string(env, array_get(lines, index).unwrap_or(Value::NIL), ne, |line| unsafe { linenoiseHistoryAdd(line) })?;
        index = index.wrapping_add(1);
    }
    Ok(lines)
}

fn set_history_max_len(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let length = integer_argument(env, args.get(0), ne)?;
    unsafe { linenoiseHistorySetMaxLen(length as c_int) };
    Ok(Value::from_fixnum(length))
}

fn load_history(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    with_c_string(env, args.get(0), ne, |path| unsafe { linenoiseHistoryLoad(path) })?;
    Ok(Value::NIL)
}

fn save_history(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    with_c_string(env, args.get(0), ne, |path| unsafe { linenoiseHistorySave(path) })?;
    Ok(Value::NIL)
}

fn clear_screen(_: *mut c_void, _: Value, _: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    unsafe { linenoiseClearScreen() };
    Ok(Value::NIL)
}

fn multi_line(_: *mut c_void, _: Value, _: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    Ok(Value::from_bool(unsafe { linenoiseGetMultiLine() } != 0))
}

fn set_multi_line(_: *mut c_void, _: Value, args: CallArgs, _: *mut c_void) -> RubyResult<Value> {
    let enabled = args.get(0).is_truthy();
    unsafe { linenoiseSetMultiLine(enabled as c_int) };
    Ok(Value::from_bool(enabled))
}

natalie_runtime::rust_call!(nat_rust_linenoise_readline, readline);
natalie_runtime::rust_call!(nat_rust_linenoise_add_history, add_history);
natalie_runtime::rust_call!(nat_rust_linenoise_history, history);
natalie_runtime::rust_call!(nat_rust_linenoise_set_history, set_history);
natalie_runtime::rust_call!(nat_rust_linenoise_set_history_max_len, set_history_max_len);
natalie_runtime::rust_call!(nat_rust_linenoise_load_history, load_history);
natalie_runtime::rust_call!(nat_rust_linenoise_save_history, save_history);
natalie_runtime::rust_call!(nat_rust_linenoise_clear_screen, clear_screen);
natalie_runtime::rust_call!(nat_rust_linenoise_multi_line, multi_line);
natalie_runtime::rust_call!(nat_rust_linenoise_set_multi_line, set_multi_line);
