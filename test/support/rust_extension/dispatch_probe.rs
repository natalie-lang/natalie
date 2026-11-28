#![no_std]

// Sends a method and returns the exit that escapes it as a value: the value
// a `throw` carries, or the raised exception. Tests use it to check that the
// runtime reports these exits instead of unwinding past native callers.

use natalie_runtime::ext::{checked_send, integer_error, thrown_value, RubyExit, Value};

// [receiver, method, arguments, keywords or nil, block or nil, private]
natalie_runtime::rust_call!(nat_test_checked_send, |env, _, args, ne| {
    let arguments = args.get(2);
    let length = natalie_runtime::ext::array_length(arguments).unwrap_or(0);
    let mut values = [Value::NIL; 8];
    let mut index = 0;
    while index < length {
        if let Some(slot) = values.get_mut(index) {
            *slot = natalie_runtime::ext::array_get(arguments, index).unwrap_or(Value::NIL);
        }
        index = index.wrapping_add(1);
    }
    let keywords = args.get(3);
    let keywords = if keywords.is_nil() { None } else { Some(keywords) };
    let public_only = !args.get(5).is_truthy();
    let arguments = values.get(..length).unwrap_or(&[]);
    match checked_send(env, args.get(0), args.get(1), arguments, keywords, args.get(4), public_only, ne) {
        Err(RubyExit::Throw(jump)) => Ok(thrown_value(jump)),
        Err(RubyExit::Exception(exception)) => Ok(Value::from_bits(exception)),
        Err(exit @ RubyExit::NativeException) => Err(exit),
        Ok(_) => integer_error(env, c"RuntimeError", c"expected a checked throw or exception", ne),
    }
});

// [first argument, the argument just past the end, the argument at the
// largest index]: lookups outside the call's arguments read nil.
natalie_runtime::rust_call!(nat_test_argument_lookup, |_, _, args, ne| {
    natalie_runtime::ext::new_array(&[args.get(0), args.get(args.len()), args.get(usize::MAX)], ne)
});
