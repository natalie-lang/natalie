#![no_std]

// Moves YAML between Ruby values and libyaml through `yaml_support.c`.
// lib/yaml.rb decides how each Ruby value is represented.

use natalie_runtime::ext::{
    array_get, array_length, new_array, send_with_arguments, string_argument, string_from_c_str, utf8_string, with_string_bytes,
    with_string_copy, CallArgs, Env, RubyResult, Value,
};

// The yaml_support.c calls, wrapped as a parser and an emitter that own
// their C objects.
mod sys {
    use core::ffi::{c_char, c_int, c_void, CStr};
    use core::marker::PhantomData;

    extern "C" {
        fn nat_yaml_parser_new(input: *const u8, length: usize) -> *mut c_void;
        fn nat_yaml_parser_next(parser: *mut c_void, value: *mut *const u8, length: *mut usize, style: *mut c_int) -> c_int;
        fn nat_yaml_parser_free(parser: *mut c_void);
        fn nat_yaml_emitter_new() -> *mut c_void;
        fn nat_yaml_emit(
            emitter: *mut c_void,
            kind: c_int,
            tag: *const u8,
            tag_length: usize,
            value: *const u8,
            length: usize,
            implicit: c_int,
            quoted_implicit: c_int,
            style: c_int,
        ) -> c_int;
        fn nat_yaml_emitter_problem(emitter: *mut c_void) -> *const c_char;
        fn nat_yaml_emitter_output(emitter: *mut c_void, length: *mut usize) -> *const u8;
        fn nat_yaml_emitter_free(emitter: *mut c_void);
    }

    // libyaml reads its input lazily, so the parser borrows it.
    pub(super) struct Parser<'input> {
        parser: *mut c_void,
        input: PhantomData<&'input [u8]>,
    }

    pub(super) struct Token<'parser> {
        pub(super) kind: c_int,
        pub(super) value: Option<&'parser [u8]>,
        pub(super) style: c_int,
    }

    impl<'input> Parser<'input> {
        pub(super) fn new(input: &'input [u8]) -> Option<Self> {
            // SAFETY: the parser reads `input.len()` bytes, which outlive it.
            let parser = unsafe { nat_yaml_parser_new(input.as_ptr(), input.len()) };
            if parser.is_null() {
                None
            } else {
                Some(Parser { parser, input: PhantomData })
            }
        }

        /// Scans the next token; its value lasts until the next scan.
        pub(super) fn next(&mut self) -> Token<'_> {
            let (mut value, mut length, mut style) = (core::ptr::null(), 0, 0);
            // SAFETY: `parser` is live and the out-parameters are locals.
            let kind = unsafe { nat_yaml_parser_next(self.parser, &mut value, &mut length, &mut style) };
            let value = if value.is_null() {
                None
            } else {
                // SAFETY: the token's `length` bytes stay put until the next scan, which needs `&mut self`.
                Some(unsafe { core::slice::from_raw_parts(value, length) })
            };
            Token { kind, value, style }
        }
    }

    impl Drop for Parser<'_> {
        fn drop(&mut self) {
            // SAFETY: `parser` came from nat_yaml_parser_new and is freed once.
            unsafe { nat_yaml_parser_free(self.parser) };
        }
    }

    pub(super) struct Emitter(*mut c_void);

    pub(super) struct Event<'a> {
        pub(super) kind: c_int,
        pub(super) tag: Option<&'a [u8]>,
        pub(super) value: Option<&'a [u8]>,
        pub(super) implicit: c_int,
        pub(super) quoted_implicit: c_int,
        pub(super) style: c_int,
    }

    fn parts(text: Option<&[u8]>) -> (*const u8, usize) {
        text.map_or((core::ptr::null(), 0), |text| (text.as_ptr(), text.len()))
    }

    impl Emitter {
        pub(super) fn new() -> Option<Self> {
            // SAFETY: no preconditions.
            let emitter = unsafe { nat_yaml_emitter_new() };
            if emitter.is_null() {
                None
            } else {
                Some(Emitter(emitter))
            }
        }

        /// False when libyaml rejects the event.
        pub(super) fn emit(&mut self, event: &Event) -> bool {
            let (tag, tag_length) = parts(event.tag);
            let (value, length) = parts(event.value);
            // SAFETY: the emitter copies the tag and value during the call.
            let ok = unsafe {
                nat_yaml_emit(self.0, event.kind, tag, tag_length, value, length, event.implicit, event.quoted_implicit, event.style)
            };
            ok != 0
        }

        pub(super) fn problem(&self) -> &CStr {
            // SAFETY: yaml_support.c returns libyaml's static message or a literal.
            unsafe { CStr::from_ptr(nat_yaml_emitter_problem(self.0)) }
        }

        pub(super) fn output(&self) -> &[u8] {
            let mut length = 0;
            // SAFETY: `self.0` is live and `length` is a local.
            let output = unsafe { nat_yaml_emitter_output(self.0, &mut length) };
            if output.is_null() {
                return &[];
            }
            // SAFETY: the buffer holds `length` bytes and only grows through `emit`, which needs `&mut self`.
            unsafe { core::slice::from_raw_parts(output, length) }
        }
    }

    impl Drop for Emitter {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from nat_yaml_emitter_new and is freed once.
            unsafe { nat_yaml_emitter_free(self.0) };
        }
    }
}

use core::ffi::c_int;
use sys::{Emitter, Event, Parser};

const NO_TOKEN: c_int = 0;
const STREAM_END_TOKEN: c_int = 2;
const BEGIN_DOCUMENT: c_int = 5;
const END_DOCUMENT: c_int = 6;

fn no_memory<T>(env: Env) -> RubyResult<T> {
    natalie_runtime::ext::integer_error(env, c"NoMemoryError", c"failed to allocate memory")
}

// Scans a String into [[type, value, style], ...], where value is the text
// of a scalar token and nil otherwise. It stops after the stream's end or a
// scan error, which is a NO_TOKEN entry. The parser works on a copy of the
// String, since appending each token runs Ruby code.
fn tokens(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let input = string_argument(env, args.get(0))?;
    with_string_copy(input, |bytes| {
        let Some(mut parser) = Parser::new(bytes) else {
            return no_memory(env);
        };
        let result = new_array(&[])?;
        loop {
            let token = parser.next();
            let text = match token.value {
                Some(value) => utf8_string(value)?,
                None => Value::NIL,
            };
            let entry = new_array(&[Value::from_fixnum(token.kind as i64), text, Value::from_fixnum(token.style as i64)])?;
            send_with_arguments(env, result, c"<<", &[entry])?;
            if token.kind == NO_TOKEN || token.kind == STREAM_END_TOKEN {
                return Ok(result);
            }
        }
    })
}

fn int_at(event: Value, index: usize) -> c_int {
    array_get(event, index).and_then(Value::as_fixnum).unwrap_or(0) as c_int
}

fn text_at(env: Env, event: Value, index: usize) -> RubyResult<Option<Value>> {
    match array_get(event, index) {
        Some(text) if !text.is_nil() => Ok(Some(string_argument(env, text)?)),
        _ => Ok(None),
    }
}

fn with_text<R>(text: Option<Value>, read: impl FnOnce(Option<&[u8]>) -> R) -> R {
    match text {
        Some(text) => with_string_bytes(text, |bytes| read(Some(bytes))),
        None => read(None),
    }
}

fn emit_event(env: Env, emitter: &mut Emitter, kind: c_int, event: Value) -> RubyResult<bool> {
    let tag = text_at(env, event, 1)?;
    let (value, implicit, quoted_implicit, style) = if kind == 0 {
        (text_at(env, event, 2)?, int_at(event, 3), int_at(event, 4), int_at(event, 5))
    } else {
        (None, int_at(event, 2), 0, int_at(event, 3))
    };
    Ok(with_text(tag, |tag| with_text(value, |value| emitter.emit(&Event { kind, tag, value, implicit, quoted_implicit, style }))))
}

// Emits a document from events built by lib/yaml.rb:
//   [0, tag, value, plain_implicit, quoted_implicit, style]  a scalar
//   [1, tag, implicit, style] / [2]                         a sequence
//   [3, tag, implicit, style] / [4]                         a mapping
// Returns [output, nil], or [nil, problem] when libyaml rejects an event.
fn emit(env: Env, _: Value, args: CallArgs) -> RubyResult<Value> {
    let events = args.get(0);
    let Some(count) = array_length(events) else {
        return natalie_runtime::ext::integer_error(env, c"TypeError", c"expected an Array of events");
    };
    let Some(mut emitter) = Emitter::new() else {
        return no_memory(env);
    };
    let mut ok = emit_event(env, &mut emitter, BEGIN_DOCUMENT, Value::NIL)?;
    let mut index: usize = 0;
    while ok && index < count {
        let event = array_get(events, index).unwrap_or(Value::NIL);
        ok = emit_event(env, &mut emitter, int_at(event, 0), event)?;
        index = index.wrapping_add(1);
    }
    if ok {
        ok = emit_event(env, &mut emitter, END_DOCUMENT, Value::NIL)?;
    }
    if !ok {
        let problem = string_from_c_str(emitter.problem())?;
        return new_array(&[Value::NIL, problem]);
    }
    let output = utf8_string(emitter.output())?;
    new_array(&[output, Value::NIL])
}

natalie_runtime::rust_call!(nat_rust_yaml_tokens, tokens);
natalie_runtime::rust_call!(nat_rust_yaml_emit, emit);
