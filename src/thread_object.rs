// Thread attributes, thread variables, and fiber-local storage.

use crate::{
    integer_methods::integer_error,
    rust_method::{rust_method, Keywords, MethodArgs},
    send_with_arguments, send_with_block, top_level_constant,
    value::{coerce_value, ValueConversion},
    RubyResult, Value,
};
use core::ffi::{c_char, c_int, c_void};

type Ne = *mut c_void;

// Shared with the native ThreadObject, which marks the name and variables
// for the collector.
#[repr(C)]
struct ThreadAttributes {
    name: *mut c_void,
    variables: *mut c_void,
    file: *const c_char,
    line: usize,
    priority: i64,
    abort_on_exception: bool,
    report_on_exception: bool,
}

const RUN: u8 = 0;
const SLEEP: u8 = 1;
const ABORTING: u8 = 2;
const DEAD: u8 = 3;
const DEAD_BY_EXCEPTION: u8 = 4;

// Room for sched_param on macOS (8 bytes) and Linux (4 bytes).
#[repr(C)]
struct SchedParam {
    priority: c_int,
    opaque: [u8; 4],
}

const SCHED_RR: c_int = 2;

extern "C" {
    fn nat_rust_thread_attributes(thread: Value) -> *mut ThreadAttributes;
    fn nat_rust_thread_status(thread: Value) -> u8;
    fn nat_rust_thread_storage(thread: Value, create: bool) -> *mut c_void;
    fn nat_rust_value_is_string(value: Value) -> bool;
    fn nat_rust_string_bytes(string: *mut c_void) -> *const u8;
    fn nat_rust_string_length(string: *mut c_void) -> usize;
    fn strlen(text: *const c_char) -> usize;
    fn pthread_self() -> usize;
    fn pthread_getschedparam(thread: usize, policy: *mut c_int, param: *mut SchedParam) -> c_int;
    fn pthread_setschedparam(thread: usize, policy: c_int, param: *const SchedParam) -> c_int;
}

fn attributes(thread: Value) -> &'static mut ThreadAttributes {
    unsafe { &mut *nat_rust_thread_attributes(thread) }
}

fn value(pointer: *mut c_void) -> Value {
    if pointer.is_null() { Value::NIL } else { Value::from_bits(pointer as u64) }
}

fn empty_array(ne: Ne) -> RubyResult<Value> {
    crate::array_object::ArrayHandle::create(0, ne).map(|(_, array)| array)
}

// Thread locals are keyed by Symbol; Strings convert.
fn local_key(env: *mut c_void, key: Value, ne: Ne) -> RubyResult<Value> {
    let mut key = key;
    if unsafe { nat_rust_value_is_string(key) } || crate::responds_to(env, key, c"to_str", ne)? {
        let string = coerce_value(env, key, ValueConversion::String, ne)?;
        key = send_with_arguments(env, string, c"to_sym", &[], ne)?;
    }
    let symbol = top_level_constant(env, c"Symbol", ne)?;
    if !send_with_arguments(env, key, c"is_a?", &[symbol], ne)?.is_truthy() {
        let message = send_with_arguments(env, key, c"inspect", &[], ne)?;
        send_with_arguments(env, message, c"<<", &[crate::format_start(c" is not a symbol", ne)?], ne)?;
        let class = top_level_constant(env, c"TypeError", ne)?;
        let exception = send_with_arguments(env, class, c"new", &[message], ne)?;
        return unsafe { crate::env::raise_prepared(env, exception.to_bits(), ne) };
    }
    Ok(key)
}

fn assert_locals_mutable(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<()> {
    if unsafe { crate::object::nat_rust_value_is_frozen(thread) } {
        return integer_error(env, c"FrozenError", c"can't modify frozen thread locals", ne);
    }
    Ok(())
}

fn status_name(status: u8) -> &'static core::ffi::CStr {
    match status {
        RUN => c"run",
        SLEEP => c"sleep",
        ABORTING => c"aborting",
        _ => c"dead",
    }
}

fn thread_status(thread: Value, ne: Ne) -> RubyResult<Value> {
    match unsafe { nat_rust_thread_status(thread) } {
        DEAD => Ok(Value::from_bool(false)),
        DEAD_BY_EXCEPTION => Ok(Value::NIL),
        status => crate::format_start(status_name(status), ne),
    }
}

// "#<Thread:0x... file:line status>".
fn thread_to_s(env: *mut c_void, thread: Value, ne: Ne) -> RubyResult<Value> {
    let class = send_with_arguments(env, thread, c"class", &[], ne)?;
    let output = crate::format_start(c"#<", ne)?;
    let push = |part: Value| send_with_arguments(env, output, c"<<", &[part], ne).map(|_| ());
    push(send_with_arguments(env, class, c"inspect", &[], ne)?)?;
    push(crate::format_start(c":0x", ne)?)?;
    let id = send_with_arguments(env, thread, c"object_id", &[], ne)?;
    push(send_with_arguments(env, id, c"to_s", &[Value::from_fixnum(16)], ne)?)?;
    let state = attributes(thread);
    if !state.file.is_null() && state.line != 0 {
        let file = state.file;
        let line = state.line;
        push(crate::format_start(c" ", ne)?)?;
        let length = unsafe { strlen(file) };
        let name = crate::string_object::string_from_bytes(file.cast(), length, crate::string_object::utf8_encoding(), ne)?;
        push(name)?;
        push(crate::format_start(c":", ne)?)?;
        push(send_with_arguments(env, Value::from_fixnum(line as i64), c"to_s", &[], ne)?)?;
    }
    push(crate::format_start(c" ", ne)?)?;
    push(crate::format_start(status_name(unsafe { nat_rust_thread_status(thread) }), ne)?)?;
    push(crate::format_start(c">", ne)?)?;
    let binary = top_level_constant(env, c"Encoding", ne)?;
    let binary = send_with_arguments(env, binary, c"const_get", &[crate::value::intern_method_name(c"BINARY", ne)?], ne)?;
    send_with_arguments(env, output, c"force_encoding", &[binary], ne)
}

fn set_name(env: *mut c_void, thread: Value, name: Value, ne: Ne) -> RubyResult<Value> {
    if name.is_nil() {
        attributes(thread).name = core::ptr::null_mut();
        return Ok(name);
    }
    let string = coerce_value(env, name, ValueConversion::String, ne)?;
    let bytes = unsafe { nat_rust_string_bytes(string.to_bits() as *mut c_void) };
    let length = unsafe { nat_rust_string_length(string.to_bits() as *mut c_void) };
    if unsafe { strlen(bytes.cast()) } != length {
        return integer_error(env, c"ArgumentError", c"string contains null byte", ne);
    }
    let copy = send_with_arguments(env, string, c"dup", &[], ne)?;
    let copy = send_with_arguments(env, copy, c"freeze", &[], ne)?;
    attributes(thread).name = copy.to_bits() as *mut c_void;
    Ok(name)
}

fn set_priority(env: *mut c_void, thread: Value, priority: Value, ne: Ne) -> RubyResult<Value> {
    let number = coerce_value(env, priority, ValueConversion::Integer, ne)?;
    let Some(number) = number.as_fixnum() else {
        return integer_error(env, c"RangeError", c"bignum too big to convert into 'long'", ne);
    };
    let clamped = if number > 3 { 3 } else if number < -3 { -3 } else { number };
    attributes(thread).priority = clamped;
    let mut param = SchedParam { priority: 0, opaque: [0; 4] };
    let mut policy = 0;
    // The scheduler may refuse; Ruby ignores that.
    unsafe {
        pthread_getschedparam(pthread_self(), &mut policy, &mut param);
        param.priority = clamped as c_int;
        pthread_setschedparam(pthread_self(), SCHED_RR, &param);
    }
    Ok(priority)
}

fn storage(thread: Value, create: bool) -> Value {
    value(unsafe { nat_rust_thread_storage(thread, create) })
}

unsafe fn thread_fetch(
    env: *mut c_void, thread: Value, args: MethodArgs, _: Keywords, block: *mut c_void, ne: Ne,
) -> RubyResult<Value> {
    let key = local_key(env, args.get(0), ne)?;
    let mut hash = storage(thread, false);
    if hash.is_nil() {
        let class = top_level_constant(env, c"Hash", ne)?;
        hash = send_with_arguments(env, class, c"new", &[], ne)?;
    }
    if args.len() > 1 {
        send_with_block(env, hash, c"fetch", &[key, args.get(1)], block, ne)
    } else {
        send_with_block(env, hash, c"fetch", &[key], block, ne)
    }
}

rust_method!(nat_rust_thread_name, |_, thread, _, _, _, _| Ok(value(attributes(thread).name)));
rust_method!(nat_rust_thread_set_name, |env, thread, args, _, _, ne| set_name(env, thread, args.get(0), ne));
rust_method!(nat_rust_thread_priority, |_, thread, _, _, _, _| Ok(Value::from_fixnum(attributes(thread).priority)));
rust_method!(nat_rust_thread_set_priority, |env, thread, args, _, _, ne| set_priority(env, thread, args.get(0), ne));
rust_method!(nat_rust_thread_status_method, |_, thread, _, _, _, ne| thread_status(thread, ne));
rust_method!(nat_rust_thread_alive_p, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(!matches!(unsafe { nat_rust_thread_status(thread) }, DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_stop_p, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(matches!(unsafe { nat_rust_thread_status(thread) }, SLEEP | DEAD | DEAD_BY_EXCEPTION)))
});
rust_method!(nat_rust_thread_to_s, |env, thread, _, _, _, ne| thread_to_s(env, thread, ne));
rust_method!(nat_rust_thread_abort_on_exception, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(attributes(thread).abort_on_exception))
});
rust_method!(nat_rust_thread_set_abort_on_exception, |_, thread, args, _, _, _| {
    attributes(thread).abort_on_exception = args.get(0).is_truthy();
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_report_on_exception, |_, thread, _, _, _, _| {
    Ok(Value::from_bool(attributes(thread).report_on_exception))
});
rust_method!(nat_rust_thread_set_report_on_exception, |_, thread, args, _, _, _| {
    attributes(thread).report_on_exception = args.get(0).is_truthy();
    Ok(args.get(0))
});
rust_method!(nat_rust_thread_variable_p, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, variables, c"key?", &[key], ne)
});
rust_method!(nat_rust_thread_variable_get, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, variables, c"[]", &[key], ne)
});
rust_method!(nat_rust_thread_variable_set, |env, thread, args, _, _, ne| {
    assert_locals_mutable(env, thread, ne)?;
    let key = local_key(env, args.get(0), ne)?;
    let new_value = args.get(1);
    if attributes(thread).variables.is_null() {
        let class = top_level_constant(env, c"Hash", ne)?;
        let hash = send_with_arguments(env, class, c"new", &[], ne)?;
        attributes(thread).variables = hash.to_bits() as *mut c_void;
    }
    let variables = value(attributes(thread).variables);
    if new_value.is_nil() {
        send_with_arguments(env, variables, c"delete", &[key], ne)?;
        return Ok(new_value);
    }
    send_with_arguments(env, variables, c"[]=", &[key, new_value], ne)?;
    Ok(new_value)
});
rust_method!(nat_rust_thread_variables, |env, thread, _, _, _, ne| {
    let variables = value(attributes(thread).variables);
    if variables.is_nil() {
        return empty_array(ne);
    }
    send_with_arguments(env, variables, c"keys", &[], ne)
});
rust_method!(nat_rust_thread_local_get, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, false);
    if hash.is_nil() {
        return Ok(Value::NIL);
    }
    send_with_arguments(env, hash, c"[]", &[key], ne)
});
rust_method!(nat_rust_thread_local_set, |env, thread, args, _, _, ne| {
    assert_locals_mutable(env, thread, ne)?;
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, true);
    send_with_arguments(env, hash, c"[]=", &[key, args.get(1)], ne)?;
    Ok(args.get(1))
});
rust_method!(nat_rust_thread_fetch, thread_fetch);
rust_method!(nat_rust_thread_key_p, |env, thread, args, _, _, ne| {
    let key = local_key(env, args.get(0), ne)?;
    let hash = storage(thread, false);
    if hash.is_nil() {
        return Ok(Value::from_bool(false));
    }
    send_with_arguments(env, hash, c"key?", &[key], ne)
});
rust_method!(nat_rust_thread_keys, |env, thread, _, _, _, ne| {
    let hash = storage(thread, false);
    if hash.is_nil() {
        return empty_array(ne);
    }
    send_with_arguments(env, hash, c"keys", &[], ne)
});
