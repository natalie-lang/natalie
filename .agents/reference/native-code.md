# Native Code

Ruby owns local variables and control flow. Native code goes in Rust: a Rust
extension (`require 'name.rs'`) or the runtime's own Rust in `src/`. The old
C++ extensions and inline C++ macros (`__inline__`, `__call__`,
`__function__`, `__define_method__`, `__bind_method__`,
`__bind_static_method__`, `__alloc_func__`, `__cxx_flags__`) are gone; the
compiler rejects them with an error.

With `require 'natalie/inline'`, a file can use these native macros:

- `__rust_call__('nat_name', arg, ...)` calls a Rust function exported with
  `rust_call!`. Every Rust callee shares one signature (environment, `self`,
  positional arguments), so it needs no declaration. Ruby exits it raises
  propagate through the caller like any other call.
- `__constant__ 'NAME', 'int', 'MACRO'` defines a constant from a C header
  macro, compiled through a C sidecar. `__c_include__` adds the header.
- `__ld_flags__` adds linker flags, such as a system library a Rust
  extension uses.

```ruby
require 'natalie/inline'
require_relative 'greeter.rs'

def greet(name)
  __rust_call__('nat_rust_greeter_greet', name)
end
```

`__rust_call__` creates no Ruby method frame, so wrap it in a Ruby method
when the call needs to look like one, and assign its result explicitly. It
takes only positional arguments: pass a block as a Proc (`&block`) and a
keyword hash as a Hash.

See "Rust calls from native macros" and "Rust extensions" in `rust.md`. For
C glue a Rust extension needs (for example code that reads a C library's
structs), `require 'name.c'` compiles and links a C file. Runtime helpers can
instead live in `src/`.
