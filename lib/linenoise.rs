#![no_std]

// Bindings for the vendored linenoise library (lib/linenoise/linenoise.c).
//
// linenoise calls the completion, hints, and highlight callbacks only while
// `linenoise()` is reading a line, so `readline` keeps the Ruby procs and its
// env in `SHARED` for that call. A Ruby error in a callback is kept there
// rather than unwinding through linenoise's C frames; later callbacks do
// nothing, and `readline` raises it once linenoise returns.

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, CStr};
use core::sync::atomic::{AtomicBool, Ordering};
use natalie_runtime::ext::{
    array_get, array_length, integer_argument, integer_error, new_array, send_with_arguments, string_argument, utf8_string,
    with_string_bytes, CallArgs, Env, RubyExit, RubyResult, Value,
};

// The linenoise and libc calls, wrapped so Rust code passes and receives
// owned or borrowed C strings. The callback trampolines turn linenoise's
// raw arguments into references for the `complete`, `hint`, and
// `highlight` functions in the parent module.
mod sys {
    use core::ffi::{c_char, c_int, c_void, CStr};

    #[repr(C)]
    struct LinenoiseCompletions {
        _private: [u8; 0],
    }

    type CompletionCallback = unsafe extern "C" fn(*const c_char, *mut LinenoiseCompletions);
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
        fn linenoiseAddCompletion(completions: *mut LinenoiseCompletions, text: *const c_char);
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
    }

    pub(super) struct NoMemory;

    // A NUL-terminated copy of some bytes on the C heap.
    pub(super) struct CText(*mut c_char);

    impl CText {
        pub(super) fn new(bytes: &[u8]) -> Result<Self, NoMemory> {
            // SAFETY: malloc has no preconditions.
            let copy = unsafe { malloc(bytes.len().wrapping_add(1)) }.cast::<u8>();
            if copy.is_null() {
                return Err(NoMemory);
            }
            // SAFETY: `copy` has room for the bytes and a NUL.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
                copy.add(bytes.len()).write(0);
            }
            Ok(CText(copy.cast()))
        }

        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: `new` ended the copy with a NUL.
            unsafe { CStr::from_ptr(self.0) }
        }

        // Hands the allocation to linenoise, which frees it with `free_hint`.
        fn into_raw(self) -> *mut c_char {
            let pointer = self.0;
            core::mem::forget(self);
            pointer
        }
    }

    impl Drop for CText {
        fn drop(&mut self) {
            // SAFETY: `self.0` is this copy's own allocation.
            unsafe { free(self.0.cast()) };
        }
    }

    // A line linenoise read, freed with linenoiseFree.
    pub(super) struct Line(*mut c_char);

    impl Line {
        pub(super) fn as_c_str(&self) -> &CStr {
            // SAFETY: linenoise returns a NUL-terminated string.
            unsafe { CStr::from_ptr(self.0) }
        }
    }

    impl Drop for Line {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from linenoise and is freed once.
            unsafe { linenoiseFree(self.0.cast()) };
        }
    }

    /// Reads a line, running the callbacks; None at end of input.
    pub(super) fn read_line(prompt: &CStr) -> Option<Line> {
        // SAFETY: `prompt` is NUL-terminated.
        let line = unsafe { linenoise(prompt.as_ptr()) };
        if line.is_null() {
            None
        } else {
            Some(Line(line))
        }
    }

    pub(super) fn set_callbacks(completion: bool, hints: bool, highlight: bool) {
        // SAFETY: the trampolines match the signatures linenoise calls.
        unsafe {
            linenoiseSetCompletionCallback(if completion { Some(complete_trampoline) } else { None });
            linenoiseSetHintsCallback(if hints { Some(hint_trampoline) } else { None });
            linenoiseSetFreeHintsCallback(Some(free_hint));
            linenoiseSetHighlightCallback(if highlight { Some(highlight_trampoline) } else { None });
        }
    }

    pub(super) struct Completions(*mut LinenoiseCompletions);

    impl Completions {
        pub(super) fn add(&mut self, text: &CStr) {
            // SAFETY: `self.0` is the list linenoise passed to this completion callback, which copies `text`.
            unsafe { linenoiseAddCompletion(self.0, text.as_ptr()) };
        }
    }

    unsafe extern "C" fn complete_trampoline(buffer: *const c_char, completions: *mut LinenoiseCompletions) {
        // SAFETY: linenoise passes its NUL-terminated line buffer.
        let line = unsafe { CStr::from_ptr(buffer) };
        super::complete(line, &mut Completions(completions));
    }

    unsafe extern "C" fn hint_trampoline(buffer: *const c_char, color: *mut c_int, bold: *mut c_int) -> *mut c_char {
        // SAFETY: as in `complete_trampoline`.
        let line = unsafe { CStr::from_ptr(buffer) };
        let Some((hint, hint_color, hint_bold)) = super::hint(line) else {
            return core::ptr::null_mut();
        };
        // SAFETY: linenoise passes pointers to its own color and bold ints.
        unsafe {
            *color = hint_color;
            *bold = hint_bold as c_int;
        }
        hint.into_raw()
    }

    unsafe extern "C" fn free_hint(hint: *mut c_void) {
        // SAFETY: `hint` is a CText allocation from `hint_trampoline`.
        unsafe { free(hint) };
    }

    unsafe extern "C" fn highlight_trampoline(buffer: *const c_char, length: *mut c_int) -> *const c_char {
        // SAFETY: as in `complete_trampoline`.
        let line = unsafe { CStr::from_ptr(buffer) };
        let highlighted = super::highlight(line);
        let shown = if highlighted.is_null() { buffer } else { highlighted };
        // SAFETY: `shown` is the line or the highlighted copy, which
        // `super::highlight` keeps until the next call or the end of
        // `readline`, as long as linenoise uses it. `length` points to
        // linenoise's own int.
        unsafe { *length = CStr::from_ptr(shown).to_bytes().len() as c_int };
        shown
    }

    pub(super) fn history_add(line: &CStr) -> c_int {
        // SAFETY: linenoise copies the NUL-terminated `line`.
        unsafe { linenoiseHistoryAdd(line.as_ptr()) }
    }

    pub(super) fn history_set_max_len(length: c_int) -> c_int {
        // SAFETY: linenoise checks the length.
        unsafe { linenoiseHistorySetMaxLen(length) }
    }

    pub(super) fn history_save(path: &CStr) -> c_int {
        // SAFETY: `path` is NUL-terminated.
        unsafe { linenoiseHistorySave(path.as_ptr()) }
    }

    pub(super) fn history_load(path: &CStr) -> c_int {
        // SAFETY: `path` is NUL-terminated.
        unsafe { linenoiseHistoryLoad(path.as_ptr()) }
    }

    /// A copy of the history entry at `index`, or None past the end.
    pub(super) fn history_line(index: usize) -> Option<Result<CText, NoMemory>> {
        let mut entries: *mut *mut c_char = core::ptr::null_mut();
        // SAFETY: `entries` is a local out-parameter.
        let count = unsafe { linenoiseHistoryGet(&mut entries) };
        if entries.is_null() || index >= count.max(0) as usize {
            return None;
        }
        // SAFETY: linenoise's history holds `count` NUL-terminated lines.
        let line = unsafe { CStr::from_ptr(*entries.add(index)) };
        Some(CText::new(line.to_bytes()))
    }

    pub(super) fn history_clear() {
        // SAFETY: no preconditions.
        unsafe { linenoiseHistoryFree() };
    }

    pub(super) fn clear_screen() {
        // SAFETY: no preconditions.
        unsafe { linenoiseClearScreen() };
    }

    pub(super) fn multi_line() -> bool {
        // SAFETY: no preconditions.
        unsafe { linenoiseGetMultiLine() != 0 }
    }

    pub(super) fn set_multi_line(enabled: bool) {
        // SAFETY: no preconditions.
        unsafe { linenoiseSetMultiLine(enabled as c_int) };
    }
}

use sys::{CText, Completions};

#[derive(Clone, Copy)]
struct Procs {
    completion: Value,
    hints: Value,
    highlight: Value,
}

struct Active {
    env: Option<Env>,
    procs: Procs,
    error: Option<RubyExit>,
    highlighted: Option<CText>,
}

const IDLE: Active =
    Active { env: None, procs: Procs { completion: Value::NIL, hints: Value::NIL, highlight: Value::NIL }, error: None, highlighted: None };

// `reading` is set by the one `readline` call that owns `active`; its
// callbacks run inside that call, on the same thread.
struct Shared {
    reading: AtomicBool,
    active: UnsafeCell<Active>,
}

// SAFETY: `active` is only reached through `with_active`.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared { reading: AtomicBool::new(false), active: UnsafeCell::new(IDLE) };

/// Runs `use_active` with the reading state. Only `readline` (after setting
/// `reading`) and the callbacks it triggers call this, and none of them
/// call it again while `use_active` runs.
fn with_active<R>(use_active: impl FnOnce(&mut Active) -> R) -> R {
    // SAFETY: per the doc comment, this is the state's only borrow, on the
    // thread that owns it.
    use_active(unsafe { &mut *SHARED.active.get() })
}

fn no_memory<T>(env: Env) -> RubyResult<T> {
    integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

fn c_text(env: Env, value: Value) -> RubyResult<CText> {
    let string = string_argument(env, value)?;
    match with_string_bytes(string, CText::new) {
        Ok(text) => Ok(text),
        Err(sys::NoMemory) => no_memory(env),
    }
}

fn text(text: &CStr) -> RubyResult<Value> {
    utf8_string(text.to_bytes())
}

// Runs a callback body with the env, unless a callback already failed.
fn run_callback<T>(body: impl FnOnce(Env, Procs) -> RubyResult<T>) -> Option<T> {
    let (env, procs) = with_active(|state| Some((state.env.filter(|_| state.error.is_none())?, state.procs)))?;
    match body(env, procs) {
        Ok(value) => Some(value),
        Err(error) => {
            with_active(|state| state.error = Some(error));
            None
        }
    }
}

fn complete(line: &CStr, completions: &mut Completions) {
    run_callback(|env, procs| {
        let input = text(line)?;
        let result = send_with_arguments(env, procs.completion, c"call", &[input])?;
        let Some(count) = array_length(result) else {
            return integer_error(env, c"TypeError", c"completion callback must return an Array");
        };
        let mut index: usize = 0;
        while index < count {
            let completion = c_text(env, array_get(result, index).unwrap_or(Value::NIL))?;
            completions.add(completion.as_c_str());
            index = index.wrapping_add(1);
        }
        Ok(())
    });
}

fn hint(line: &CStr) -> Option<(CText, c_int, bool)> {
    run_callback(|env, procs| {
        let input = text(line)?;
        let result = send_with_arguments(env, procs.hints, c"call", &[input])?;
        if result.is_nil() {
            return Ok(None);
        }
        let size = array_length(result).unwrap_or(0);
        if !(2..=3).contains(&size) {
            return integer_error(env, c"ArgumentError", c"hints callback must return an array of 2 or 3 elements");
        }
        let hint = c_text(env, array_get(result, 0).unwrap_or(Value::NIL))?;
        let color = integer_argument(env, array_get(result, 1).unwrap_or(Value::NIL))?;
        let bold = size == 3 && array_get(result, 2).is_some_and(Value::is_truthy);
        Ok(Some((hint, color as c_int, bold)))
    })
    .flatten()
}

// The highlighted line, or null. The reading state owns it until the next
// call or the end of `readline`.
fn highlight(line: &CStr) -> *const c_char {
    let highlighted = run_callback(|env, procs| {
        let input = text(line)?;
        let result = send_with_arguments(env, procs.highlight, c"call", &[input])?;
        c_text(env, result)
    });
    with_active(|state| {
        state.highlighted = highlighted;
        state.highlighted.as_ref().map_or(core::ptr::null(), |text| text.as_c_str().as_ptr())
    })
}

// [prompt, completion, hints, highlight]; each callback is a Proc or nil.
fn readline(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let (completion, hints, highlighter) = (args.get(1), args.get(2), args.get(3));
    if SHARED.reading.swap(true, Ordering::Acquire) {
        return integer_error(env, c"RuntimeError", c"Linenoise.readline is already reading a line");
    }
    let procs = Procs { completion, hints, highlight: highlighter };
    with_active(|state| *state = Active { env: Some(env), procs, error: None, highlighted: None });
    sys::set_callbacks(!completion.is_nil(), !hints.is_nil(), !highlighter.is_nil());
    let line = c_text(env, args.get(0)).map(|prompt| sys::read_line(prompt.as_c_str()));
    let error = with_active(|state| core::mem::replace(state, IDLE).error);
    SHARED.reading.store(false, Ordering::Release);
    let result = match line? {
        Some(line) => text(line.as_c_str()),
        None => Ok(Value::NIL),
    };
    if let Some(error) = error {
        return Err(error);
    }
    result
}

fn add_history(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    sys::history_add(c_text(env, args.get(0))?.as_c_str());
    Ok(args.get(0))
}

fn history(env: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    let result = new_array(&[])?;
    let mut index: usize = 0;
    while let Some(line) = sys::history_line(index) {
        let Ok(line) = line else {
            return no_memory(env);
        };
        let line = text(line.as_c_str())?;
        send_with_arguments(env, result, c"<<", &[line])?;
        index = index.wrapping_add(1);
    }
    Ok(result)
}

fn set_history(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let lines = args.get(0);
    let Some(count) = array_length(lines) else {
        return integer_error(env, c"TypeError", c"history must be an Array");
    };
    sys::history_clear();
    let mut index: usize = 0;
    while index < count {
        sys::history_add(c_text(env, array_get(lines, index).unwrap_or(Value::NIL))?.as_c_str());
        index = index.wrapping_add(1);
    }
    Ok(lines)
}

fn set_history_max_len(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let length = integer_argument(env, args.get(0))?;
    sys::history_set_max_len(length as c_int);
    Ok(Value::from_fixnum(length))
}

fn load_history(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    sys::history_load(c_text(env, args.get(0))?.as_c_str());
    Ok(Value::NIL)
}

fn save_history(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    sys::history_save(c_text(env, args.get(0))?.as_c_str());
    Ok(Value::NIL)
}

fn clear_screen(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    sys::clear_screen();
    Ok(Value::NIL)
}

fn multi_line(_: Env, _: Value, _: CallArgs) -> RubyResult<Value> {
    Ok(Value::from_bool(sys::multi_line()))
}

fn set_multi_line(_: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let enabled = args.get(0).is_truthy();
    sys::set_multi_line(enabled);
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
