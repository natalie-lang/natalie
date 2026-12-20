// Byte operations for the StringIO default gem. A Ruby Array keeps the
// shared state visible to the collector, including when a stream is copied.
use crate::{
    array_object::ArrayObject,
    env::EnvRef,
    integer_methods::integer_error,
    object::Gc,
    rust_call::{rust_call, CallArgs},
    string_object as string, RubyResult, Value,
};
use core::ffi::c_void;

// Keep in sync with ext/stringio-patches/stringio.rb.
const BUFFER: usize = 0;
const POS: usize = 1;
const LINENO: usize = 2;
const LOCK: usize = 3;
const ENCODING: usize = 4;

rust_call!(nat_rust_stringio_options, |env, _, args| {
    let mut options = crate::ioutil::empty_options();
    let kwargs = args.get(1);
    // The caller gives us a fresh keyword hash. The IO parser consumes it.
    if crate::object::type_of(kwargs) != crate::object::HASH {
        return integer_error(env, c"TypeError", c"expected keyword arguments");
    }
    crate::ioutil::parse_stringio_options(env, args.get(0), kwargs, &mut options)?;
    let flags = if options.has_mode { Value::from_fixnum(options.flags as i64) } else { Value::NIL };
    let encoding = if options.external_encoding.is_null() { Value::NIL } else { Value::from_bits(options.external_encoding as u64) };
    Gc::<ArrayObject>::from_values(&[flags, encoding, Value::from_bool(options.bom)])
});

fn locked(env: EnvRef, args: CallArgs, op: impl FnOnce(Gc<ArrayObject>, Value, usize) -> RubyResult<Value>) -> RubyResult<Value> {
    let Some(state) = Gc::<ArrayObject>::from_value(args.get(0)) else {
        return integer_error(env, c"IOError", c"uninitialized stream");
    };
    let mutex = state.get(LOCK).unwrap_or(Value::NIL);
    crate::thread_object::with_mutex(env, mutex, || {
        crate::assert_not_frozen(env, state.value())?;
        let buffer = state.get(BUFFER).unwrap_or(Value::NIL);
        let Some(pos) = state.get(POS).and_then(Value::as_fixnum).filter(|n| *n >= 0) else {
            return integer_error(env, c"IOError", c"invalid stream position");
        };
        if !buffer.is_nil() && !crate::object::is_string(buffer) {
            return integer_error(env, c"TypeError", c"invalid stream buffer");
        }
        op(state, buffer, pos as usize)
    })
}

// Try a binary append without converting arguments or calling back into
// Ruby. Return nil before changing anything if the general path is needed.
rust_call!(nat_rust_stringio_append, |env, _, args| locked(env, args, |state, buffer, pos| {
    if buffer.is_nil() {
        return Ok(Value::NIL);
    }
    let output = buffer.to_bits() as *mut c_void;
    if string::string_encoding(output) != crate::encoding::nat_rust_binary_encoding()
        || pos != string::string_length_at(output)
        || crate::object::value_is_frozen(buffer)
        || string::string_is_chilled(output)
        || string::temporarily_locked(buffer)
    {
        return Ok(Value::NIL);
    }
    let Some(parts) = Gc::<ArrayObject>::from_value(args.get(1)) else { return Ok(Value::NIL) };
    // A short, stable snapshot handles multi-part writes without allocating
    // or holding the arguments' storage lock while growing the String.
    let mut sources = [Value::NIL; 8];
    let Some(sources) = sources.get_mut(..parts.len()) else { return Ok(Value::NIL) };
    for (i, source) in sources.iter_mut().enumerate() {
        *source = parts.get(i).unwrap_or(Value::NIL);
        if !crate::object::is_string(*source) || source.to_bits() == buffer.to_bits() {
            return Ok(Value::NIL);
        }
    }
    for source in sources {
        string::append_distinct_string(output, source.to_bits() as *mut c_void)?;
    }
    let size = string::string_length_at(output);
    state.set(POS, Value::from_nonnegative_fixnum(size));
    Ok(Value::from_nonnegative_fixnum(size.saturating_sub(pos)))
}));

rust_call!(nat_rust_stringio_read_all, |env, _, args| locked(env, args, |state, buffer, pos| {
    if buffer.is_nil() {
        return Ok(Value::NIL);
    }
    let ptr = buffer.to_bits() as *mut c_void;
    let len = string::string_length_at(ptr).saturating_sub(pos);
    let result = string::copy_string_span(ptr, pos, len)?;
    if let Some(encoding) = state.get(ENCODING).filter(|enc| crate::object::is_encoding(*enc)) {
        string::set_encoding(result.to_bits() as *mut c_void, encoding.to_bits() as *mut c_void);
    }
    state.set(POS, Value::from_nonnegative_fixnum(pos + len));
    Ok(result)
}));

rust_call!(nat_rust_stringio_rewind, |env, _, args| locked(env, args, |state, _, _| {
    state.set(POS, Value::from_fixnum(0));
    state.set(LINENO, Value::from_fixnum(0));
    Ok(Value::from_fixnum(0))
}));

rust_call!(nat_rust_stringio_truncate, |env, _, args| {
    let length = crate::ext::integer_argument(env, args.get(1))?;
    if length < 0 {
        return crate::ext::raise_errno_code(env, crate::io_object::EINVAL);
    }
    locked(env, args, |_, buffer, _| {
        if !buffer.is_nil() {
            crate::assert_not_frozen(env, buffer)?;
            string::resize_bytes(buffer, length as usize)?;
        }
        Ok(Value::from_fixnum(0))
    })
});
