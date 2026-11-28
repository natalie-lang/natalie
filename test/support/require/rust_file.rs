#![no_std]

use natalie_runtime::ext::format_start;

natalie_runtime::rust_call!(nat_test_rust_file, |_, _, _| format_start(c"rust_file"));
