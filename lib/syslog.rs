#![no_std]

// Syslog's connection state, kept here rather than on the Ruby module so
// it adds no Ruby-visible instance variables.

use core::ffi::{c_char, c_int, c_void};
use natalie_runtime::ext::{
    box_integer_magnitude, integer_argument, integer_error, new_array, string_bytes, string_from_c_str, CallArgs, RubyResult, Value,
};

extern "C" {
    fn openlog(ident: *const c_char, options: c_int, facility: c_int);
    fn closelog();
    fn syslog(priority: c_int, format: *const c_char, ...);
    fn setlogmask(mask: c_int) -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

struct State {
    ident: *mut c_char,
    options: c_int,
    facility: c_int,
    mask: c_int,
    opened: bool,
}

static mut STATE: State = State { ident: core::ptr::null_mut(), options: -1, facility: -1, mask: -1, opened: false };

fn state() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

fn runtime_error<T>(env: *mut c_void, message: &core::ffi::CStr, ne: *mut c_void) -> RubyResult<T> {
    integer_error(env, c"RuntimeError", message, ne)
}

fn native_int(env: *mut c_void, value: Value, ne: *mut c_void) -> RubyResult<c_int> {
    Ok(integer_argument(env, value, ne)? as c_int)
}

fn int_value(number: c_int, ne: *mut c_void) -> RubyResult<Value> {
    box_integer_magnitude((number as i64).unsigned_abs(), number < 0, ne)
}

fn c_copy(string: Value) -> *mut c_char {
    let (bytes, length) = string_bytes(string);
    let copy = unsafe { malloc(length.wrapping_add(1)) }.cast::<u8>();
    let mut index = 0;
    while index < length {
        unsafe { copy.add(index).write(bytes.add(index).read()) };
        index = index.wrapping_add(1);
    }
    unsafe { copy.add(length).write(0) };
    copy.cast()
}

fn syslog_open(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let state = state();
    if state.opened {
        return runtime_error(env, c"syslog already open", ne);
    }
    let options = native_int(env, args.get(1), ne)?;
    let facility = native_int(env, args.get(2), ne)?;
    state.ident = c_copy(args.get(0));
    state.options = options;
    state.facility = facility;
    unsafe { openlog(state.ident, options, facility) };
    // setlogmask(0) returns the current mask without changing it.
    state.mask = unsafe { setlogmask(0) };
    unsafe { setlogmask(state.mask) };
    state.opened = true;
    Ok(Value::NIL)
}

fn syslog_close(env: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let state = state();
    if !state.opened {
        return runtime_error(env, c"syslog not opened", ne);
    }
    unsafe {
        closelog();
        free(state.ident.cast());
    }
    *state = State { ident: core::ptr::null_mut(), options: -1, facility: -1, mask: -1, opened: false };
    Ok(Value::NIL)
}

fn syslog_write(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    if !state().opened {
        return runtime_error(env, c"must open syslog before write", ne);
    }
    let priority = native_int(env, args.get(0), ne)?;
    let message = c_copy(args.get(1));
    unsafe {
        syslog(priority, c"%s".as_ptr(), message);
        free(message.cast());
    }
    Ok(Value::NIL)
}

fn syslog_set_mask(env: *mut c_void, _: Value, args: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let state = state();
    if !state.opened {
        return runtime_error(env, c"must open syslog before setting log mask", ne);
    }
    state.mask = native_int(env, args.get(0), ne)?;
    unsafe { setlogmask(state.mask) };
    Ok(Value::NIL)
}

fn syslog_state(_: *mut c_void, _: Value, _: CallArgs, ne: *mut c_void) -> RubyResult<Value> {
    let state = state();
    if !state.opened {
        return Ok(Value::NIL);
    }
    let values = [string_from_c_str(state.ident, ne)?, int_value(state.options, ne)?, int_value(state.facility, ne)?, int_value(state.mask, ne)?];
    new_array(&values, ne)
}

natalie_runtime::rust_call!(nat_rust_syslog_open, syslog_open);
natalie_runtime::rust_call!(nat_rust_syslog_close, syslog_close);
natalie_runtime::rust_call!(nat_rust_syslog_write, syslog_write);
natalie_runtime::rust_call!(nat_rust_syslog_set_mask, syslog_set_mask);
natalie_runtime::rust_call!(nat_rust_syslog_state, syslog_state);
