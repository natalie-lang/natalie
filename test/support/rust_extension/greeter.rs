#![no_std]

use natalie_runtime::ext::{format_start, integer_error, send_with_arguments};

natalie_runtime::rust_call!(nat_rust_greeter_greet, |env, _, args, ne| {
    let greeting = format_start(c"hello, ", ne)?;
    send_with_arguments(env, greeting, c"+", &[args.get(0)], ne)
});

natalie_runtime::rust_call!(nat_rust_greeter_fail, |env, _, _, ne| integer_error(env, c"ArgumentError", c"no greeting", ne));
