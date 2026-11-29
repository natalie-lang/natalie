# Project Structure and Architecture

Natalie is an ahead-of-time Ruby implementation with a Rust runtime.

- `bin/natalie` runs the compiler under host Ruby. `bin/nat` runs the self-hosted compiler.
- `lib/natalie/compiler/`: compiler passes, instructions, and the LLVM backend. Instructions implement `generate_llvm`.
- `lib/natalie/compiler/native_build.rb` and `native_build/`: platform settings, native source rendering, linking, and package flags. Keep these utilities independent of Ruby code generation.
- `src/` contains the runtime crate rooted at `src/rust_runtime.rs`, C platform helpers, and builtin Ruby files. `include/` contains the C headers.
- `lib/`: Ruby standard-library implementations; `ext/`: bundled dependencies.
- `spec/`: imported ruby/spec conformance tests; `test/`: Natalie-specific tests and host Ruby integration tests.
- `examples/`: sample programs and assets; `tools/`: development utilities; `build/`: generated artifacts.
