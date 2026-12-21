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

// Keep in sync with ext/stringio/lib/stringio.rb.
const BUFFER: usize = 0;
const POS: usize = 1;
const LINENO: usize = 2;
const LOCK: usize = 3;
const ENCODING: usize = 4;
const FLAGS: usize = 5;

enum Access {
    Read,
    Write,
    Rewind,
}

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

struct Stream {
    state: Gc<ArrayObject>,
    buffer: Value,
    pos: usize,
    encoding: Value,
}

// The first argument is the shared state. Reads and writes also pass the
// close flag from this handle, since copies can be closed independently.
fn locked(env: EnvRef, receiver: Value, args: CallArgs, access: Access, op: impl FnOnce(Stream) -> RubyResult<Value>) -> RubyResult<Value> {
    let Some(state) = Gc::<ArrayObject>::from_value(args.get(0)) else {
        return integer_error(env, c"IOError", c"uninitialized stream");
    };
    crate::assert_not_frozen(env, receiver)?;
    let mutex = state.get(LOCK).unwrap_or(Value::NIL);
    crate::thread_object::with_mutex(env, mutex, || {
        crate::assert_not_frozen(env, state.value())?;
        let Some(fields) = state.snapshot::<{ FLAGS + 1 }>() else {
            return integer_error(env, c"IOError", c"invalid stream state");
        };
        let Some(flags) = fields[FLAGS].as_fixnum() else {
            return integer_error(env, c"IOError", c"invalid stream mode");
        };
        let closed = args.get(1).is_truthy();
        match access {
            Access::Read if closed || !crate::io_object::readable_flags(flags as i32) => {
                return integer_error(env, c"IOError", c"not opened for reading");
            }
            Access::Write if closed || !crate::io_object::writable_flags(flags as i32) => {
                return integer_error(env, c"IOError", c"not opened for writing");
            }
            _ => {}
        }
        let buffer = fields[BUFFER];
        let Some(pos) = fields[POS].as_fixnum().filter(|n| *n >= 0) else {
            return integer_error(env, c"IOError", c"invalid stream position");
        };
        if !buffer.is_nil() && !crate::object::is_string(buffer) {
            return integer_error(env, c"TypeError", c"invalid stream buffer");
        }
        op(Stream { state, buffer, pos: pos as usize, encoding: fields[ENCODING] })
    })
}

// Try an append without converting arguments or calling back into
// Ruby. Return nil before changing anything if the general path is needed.
rust_call!(nat_rust_stringio_append, |env, receiver, args| locked(env, receiver, args, Access::Write, |stream| {
    let Stream { state, buffer, pos, encoding } = stream;
    if buffer.is_nil() {
        return Ok(Value::NIL);
    }
    let output = buffer.to_bits() as *mut c_void;
    let target = string::string_encoding(output);
    if (!encoding.is_nil() && encoding.to_bits() != target as u64)
        || pos != string::string_length_at(output)
        || crate::object::value_is_frozen(buffer)
        || string::string_is_chilled(output)
        || string::temporarily_locked(buffer)
    {
        return Ok(Value::NIL);
    }
    let binary = target == crate::encoding::nat_rust_binary_encoding();
    for i in 2..args.len() {
        let source = args.get(i);
        if !crate::object::is_string(source)
            || source.to_bits() == buffer.to_bits()
            || (!binary && string::string_encoding(source.to_bits() as *mut c_void) != target)
        {
            return Ok(Value::NIL);
        }
    }
    for i in 2..args.len() {
        string::append_distinct_string(output, args.get(i).to_bits() as *mut c_void)?;
    }
    let size = string::string_length_at(output);
    state.set(POS, Value::from_nonnegative_fixnum(size));
    Ok(Value::from_nonnegative_fixnum(size.saturating_sub(pos)))
}));

rust_call!(nat_rust_stringio_read_all, |env, receiver, args| locked(env, receiver, args, Access::Read, |stream| {
    let Stream { state, buffer, pos, encoding } = stream;
    if buffer.is_nil() {
        return Ok(Value::NIL);
    }
    let result = string::copy_string_tail(buffer, pos, encoding)?;
    let len = string::string_length_at(result.to_bits() as *mut c_void);
    state.set(POS, Value::from_nonnegative_fixnum(pos + len));
    Ok(result)
}));

rust_call!(nat_rust_stringio_rewind, |env, receiver, args| locked(env, receiver, args, Access::Rewind, |stream| {
    let state = stream.state;
    state.set(POS, Value::from_fixnum(0));
    state.set(LINENO, Value::from_fixnum(0));
    Ok(Value::from_fixnum(0))
}));

rust_call!(nat_rust_stringio_truncate, |env, receiver, args| {
    let length = crate::ext::integer_argument(env, args.get(2))?;
    locked(env, receiver, args, Access::Write, |stream| {
        if length < 0 {
            return crate::ext::raise_errno_code(env, crate::io_object::EINVAL);
        }
        let buffer = stream.buffer;
        if !buffer.is_nil() {
            crate::assert_not_frozen(env, buffer)?;
            string::resize_bytes(buffer, length as usize)?;
        }
        Ok(Value::from_fixnum(0))
    })
});
