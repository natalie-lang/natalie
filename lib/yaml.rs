#![no_std]

// Moves YAML between Ruby values and libyaml through `yaml_support.c`.
// lib/yaml.rb decides how each Ruby value is represented.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    array_get, array_length, new_array, send_with_arguments, string_argument, string_bytes, string_from_c_str, utf8_string,
    CallArgs, RubyResult, Value,
};

extern "C" {
    fn nat_yaml_parser_new(input: *const u8, length: usize) -> *mut c_void;
    fn nat_yaml_parser_next(parser: *mut c_void, value: *mut *const u8, length: *mut usize, style: *mut c_int) -> c_int;
    fn nat_yaml_parser_free(parser: *mut c_void);
    fn nat_yaml_emitter_new() -> *mut c_void;
    fn nat_yaml_emit(
        emitter: *mut c_void, kind: c_int, tag: *const u8, tag_length: usize, value: *const u8, length: usize, implicit: c_int,
        quoted_implicit: c_int, style: c_int,
    ) -> c_int;
    fn nat_yaml_emitter_problem(emitter: *mut c_void) -> *const c_char;
    fn nat_yaml_emitter_output(emitter: *mut c_void, length: *mut usize) -> *const u8;
    fn nat_yaml_emitter_free(emitter: *mut c_void);
}

const NO_TOKEN: c_int = 0;
const STREAM_END_TOKEN: c_int = 2;
const BEGIN_DOCUMENT: c_int = 5;
const END_DOCUMENT: c_int = 6;

struct Parser(*mut c_void);

impl Drop for Parser {
    fn drop(&mut self) {
        unsafe { nat_yaml_parser_free(self.0) };
    }
}

struct Emitter(*mut c_void);

impl Drop for Emitter {
    fn drop(&mut self) {
        unsafe { nat_yaml_emitter_free(self.0) };
    }
}

fn no_memory<T>(env: *mut c_void, ne: *mut c_void) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory", ne)
}

// Scans a String into [[type, value, style], ...], where value is the text
// of a scalar token and nil otherwise. It stops after the stream's end or a
// scan error, which is a NO_TOKEN entry.
fn tokens(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let input = string_argument(env, args.get(0), ne)?;
    let (bytes, length) = string_bytes(input);
    let parser = unsafe { nat_yaml_parser_new(bytes, length) };
    if parser.is_null() {
        return no_memory(env, ne);
    }
    let parser = Parser(parser);
    let result = new_array(&[], ne)?;
    loop {
        let (mut value, mut length, mut style) = (core::ptr::null(), 0, 0);
        let kind = unsafe { nat_yaml_parser_next(parser.0, &mut value, &mut length, &mut style) };
        let text = if value.is_null() { Value::NIL } else { utf8_string(value, length, ne)? };
        let token = new_array(&[Value::from_fixnum(kind as i64), text, Value::from_fixnum(style as i64)], ne)?;
        send_with_arguments(env, result, c"<<", &[token], ne)?;
        if kind == NO_TOKEN || kind == STREAM_END_TOKEN {
            return Ok(result);
        }
    }
}

fn int_at(event: Value, index: usize) -> c_int {
    array_get(event, index).and_then(Value::as_fixnum).unwrap_or(0) as c_int
}

fn text_at(env: *mut c_void, event: Value, index: usize, ne: *mut c_void) -> RubyResult<(*const u8, usize)> {
    match array_get(event, index) {
        Some(text) if !text.is_nil() => Ok(string_bytes(string_argument(env, text, ne)?)),
        _ => Ok((core::ptr::null(), 0)),
    }
}

fn emit_event(env: *mut c_void, emitter: &Emitter, kind: c_int, event: Value, ne: *mut c_void) -> RubyResult<bool> {
    let (tag, tag_length) = text_at(env, event, 1, ne)?;
    let (value, length, implicit, quoted, style) = if kind == 0 {
        let (value, length) = text_at(env, event, 2, ne)?;
        (value, length, int_at(event, 3), int_at(event, 4), int_at(event, 5))
    } else {
        (core::ptr::null(), 0, int_at(event, 2), 0, int_at(event, 3))
    };
    Ok(unsafe { nat_yaml_emit(emitter.0, kind, tag, tag_length, value, length, implicit, quoted, style) } != 0)
}

// Emits a document from events built by lib/yaml.rb:
//   [0, tag, value, plain_implicit, quoted_implicit, style]  a scalar
//   [1, tag, implicit, style] / [2]                         a sequence
//   [3, tag, implicit, style] / [4]                         a mapping
// Returns [output, nil], or [nil, problem] when libyaml rejects an event.
fn emit(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let events = args.get(0);
    let Some(count) = array_length(events) else {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"expected an Array of events", ne);
    };
    let emitter = unsafe { nat_yaml_emitter_new() };
    if emitter.is_null() {
        return no_memory(env, ne);
    }
    let emitter = Emitter(emitter);
    let mut ok = emit_event(env, &emitter, BEGIN_DOCUMENT, Value::NIL, ne)?;
    let mut index: usize = 0;
    while ok && index < count {
        let event = array_get(events, index).unwrap_or(Value::NIL);
        ok = emit_event(env, &emitter, int_at(event, 0), event, ne)?;
        index = index.wrapping_add(1);
    }
    if ok {
        ok = emit_event(env, &emitter, END_DOCUMENT, Value::NIL, ne)?;
    }
    if !ok {
        let problem = string_from_c_str(unsafe { nat_yaml_emitter_problem(emitter.0) }, ne)?;
        return new_array(&[Value::NIL, problem], ne);
    }
    let mut length = 0;
    let output = unsafe { nat_yaml_emitter_output(emitter.0, &mut length) };
    let output = utf8_string(output, length, ne)?;
    new_array(&[output, Value::NIL], ne)
}

natalie_runtime::rust_call!(nat_rust_yaml_tokens, tokens);
natalie_runtime::rust_call!(nat_rust_yaml_emit, emit);
