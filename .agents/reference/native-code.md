# Native Code

Use native method bindings for builtins implemented in Rust. Use
`rust_call!` when a Ruby method needs a native operation at a specific
point in its control flow. See [Runtime](rust.md#native-method-bindings) for
the binding generator.

## Native macros

Call native macros without a receiver in any Ruby file Natalie compiles.

- `rust_call!('nat_rust_name', arg, ...)` calls a function exported with
  Rust's `natalie_runtime::rust_call!` macro. The compiler expects a string
  literal naming the symbol and positional arguments. In a method defined
  with `...`, a trailing `...` forwards the method's argument values after
  any explicit arguments, including a trailing keyword hash. The native
  call does not receive the block. Pass a block as a Proc when needed.
- `c_constant! 'NAME', 'int', 'MACRO'` defines a constant from a C header
  macro. Declare the header with `c_include! '<header.h>'`. An optional
  second argument to `c_include!` guards the include with a macro.
- `ld_flags!` adds linker flags for native dependencies.

From a Ruby file next to `greeter.rs`:

```ruby
require_relative 'greeter.rs'

def greet(name)
  rust_call!('nat_rust_greeter_greet', name)
end
```

`natalie_runtime::rust_call!` adapts a body of the form
`fn(env, receiver, CallArgs) -> RubyResult<Value>`. The receiver is the Ruby
call site's `self`. A missing argument reads as nil through `CallArgs::get`.
The macro call adds no Ruby frame, and its checked exit propagates through
its caller.

The backend generates a C sidecar for `c_constant!` values and their presence
flags. The compiled Ruby code sets each constant only when the platform
defines it. This uses the target compiler and headers, so it works during
cross-compilation.

## Extensions

`require 'name.rs'` or `require_relative 'name.rs'` compiles and links a
`#![no_std]` Rust extension. Export functions with
`natalie_runtime::rust_call!` and use the helpers in `natalie_runtime::ext`.
The Ruby file calls the symbols with `rust_call!`; loading the Rust source
requires no separate initializer. See `test/support/rust_extension/greeter.rs`.

- Rake emits `build/libnatalie_runtime.rmeta` for extension compilation.
  `LlvmBackend#rust_extension_objects` uses it and caches objects by source,
  compiler flags, and metadata timestamp.
- Extensions don't use `alloc` (`Vec`, `Box`, `String`): its generics would be
  instantiated in the extension object and need the runtime's allocator
  symbols. Use stack buffers or C-heap buffers that free themselves on drop.
- Read a String argument's bytes with `ext::with_string_bytes(value, |bytes| ..)`
  for short work; it holds the GC lock, so the closure must not block, run
  Ruby code, or change a String. Use `ext::with_string_copy` for work that
  blocks or calls Ruby.
- Put each C function behind a safe wrapper in a private `mod sys`, with the
  `unsafe` and its `// SAFETY:` comment there, so method bodies need none.
  `lib/zlib.rs` is the smallest example.
- Use `ext::native_data_class(env, klass)` before creating subclasses of a
  class that holds native data. Install a pointer and cleanup function with
  `set_native_data`, and reach it through one `with_*` helper that lends it to
  a closure. Return failures from the closure and raise them after the borrow
  ends, since raising runs Ruby code. Keep Ruby references in traced storage;
  the collector runs cleanup but does not trace through the native pointer.
- Use `require 'name.c'` for platform-dependent C glue, such as wrappers
  around platform structs or header macros. The backend compiles those files
  with the target C compiler. With a build directory, the cache tracks their
  headers and compiler flags. Runtime platform helpers live in `src/`.
- For a source-built Ruby C extension, put a `name.natext` file on the load
  path and `require 'name'`. The file declares one `source path.c`, zero or
  more `include directory` entries, and any `require feature` calls the C
  initializer makes. Source and include paths are relative to the declaration.
  Natalie compiles the source against its Ruby C API headers and calls the
  standard `Init_name(void)` function when Ruby requires the feature.
  During initialization, `rb_require` loads declared dependencies at the call
  site with the same loaded-feature tracking as Ruby. See
  `test/support/c_extension/bridge.natext`.
- For an installed gem, place a `natalie.requires` file alongside its
  `extconf.rb` to declare the Ruby features loaded by the native extension.
  Use one feature name per line. The gem installer copies the declarations
  into the generated `.natext` file.
- Rake patches the vendored JSON and StringScanner sources in staging
  directories and uses the same extension builder as `bin/gem install`.
  The builder runs upstream `extconf.rb` scripts and writes static archives
  and `.natext` descriptors under `build/stdlib/lib/`. Rake supplies the Ruby
  dependencies loaded by the C initializers and the Onigmo headers for
  StringScanner.
- When calling Ruby from a C callback, preserve the calling environment and
  record a Ruby exit. Return it after the C library call finishes.
  `lib/linenoise.rs` shows this pattern.
- Executables, shared libraries, REPL input, and relocatable object output
  link their Rust and C extensions. Two relocatable outputs carrying the same
  extension will define the same symbols if linked together.
