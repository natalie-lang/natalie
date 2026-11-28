#![no_std]

// Small native functions for compiler and REPL tests.

use natalie_runtime::ext::{float_value, integer_argument, integer_error, new_float, send_with_arguments};

// [left, right] => left - right
natalie_runtime::rust_call!(nat_test_subtract, |env, _, args, ne| send_with_arguments(env, args.get(0), c"-", &[args.get(1)], ne));

// [value, proc] => proc.call(value)
natalie_runtime::rust_call!(nat_test_apply, |env, _, args, ne| send_with_arguments(env, args.get(1), c"call", &[args.get(0)], ne));

// [number, factor] => number * factor as a Float
natalie_runtime::rust_call!(nat_test_scale, |env, _, args, ne| {
    let number = float_value(args.get(0)).unwrap_or(0.0);
    let factor = integer_argument(env, args.get(1), ne)?;
    new_float(number * factor as f64, ne)
});

natalie_runtime::rust_call!(nat_test_fail, |env, _, _, ne| integer_error(env, c"RuntimeError", c"native extension failure", ne));
