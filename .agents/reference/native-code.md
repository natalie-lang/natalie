# Native Code

Use native method bindings for builtins implemented in Rust. Use
`__rust_call__` when a Ruby method needs a native operation at a specific
point in its control flow. See [Runtime](rust.md#native-method-bindings) for
the binding generator.

## Native macros

A file enables native macros with `require 'natalie/inline'`.

- `__rust_call__('nat_rust_name', arg, ...)` calls a function exported with
  `rust_call!`. The compiler expects a literal symbol name and positional
  arguments. Pass a block as a Proc and keyword values as an explicit hash
  when needed.
- `__constant__ 'NAME', 'int', 'MACRO'` defines a constant from a C header
  macro. Declare the header with `__c_include__ '<header.h>'`. An optional
  second argument to `__c_include__` guards the include with a macro.
- `__ld_flags__` adds linker flags for native dependencies.

From a Ruby file next to `greeter.rs`:

```ruby
require 'natalie/inline'
require_relative 'greeter.rs'

def greet(name)
  __rust_call__('nat_rust_greeter_greet', name)
end
```

`rust_call!` adapts a body of the form
`fn(env, receiver, CallArgs) -> RubyResult<Value>`. The receiver is the Ruby
call site's `self`. A missing argument reads as nil through `CallArgs::get`.
The macro call adds no Ruby frame, and its checked exit propagates through
its caller.

The backend generates a C sidecar for `__constant__` values and their presence
flags. The compiled Ruby code sets each constant only when the platform
defines it. This uses the target compiler and headers, so it works during
cross-compilation.

## Extensions

`require 'name.rs'` or `require_relative 'name.rs'` compiles and links a
`#![no_std]` Rust extension. Export functions with
`natalie_runtime::rust_call!` and use the helpers in `natalie_runtime::ext`.
The Ruby file calls the symbols with `__rust_call__`; loading the Rust source
requires no separate initializer. See `test/support/rust_extension/greeter.rs`.

- Rake emits `build/libnatalie_runtime.rmeta` for extension compilation.
  `LlvmBackend#rust_extension_objects` uses it and caches objects by source,
  compiler flags, and metadata timestamp.
- Use `ext::native_data_class(env, klass)` before creating subclasses of a
  class that holds native data. Install a pointer and cleanup function with
  `set_native_data`, and retrieve it with `native_data`. Keep Ruby references
  in traced storage. The collector runs cleanup but does not trace through
  the native pointer.
- Use `require 'name.c'` for platform-dependent C glue, such as wrappers
  around platform structs or header macros. The backend compiles those files
  with the target C compiler. With a build directory, the cache tracks their
  headers and compiler flags. Runtime platform helpers live in `src/`.
- When calling Ruby from a C callback, preserve the calling environment and
  record a Ruby exit. Return it after the C library call finishes.
  `lib/linenoise.rs` shows this pattern.
- Executables, shared libraries, REPL input, and relocatable object output
  link their Rust and C extensions. Two relocatable outputs carrying the same
  extension will define the same symbols if linked together.
