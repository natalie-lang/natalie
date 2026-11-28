# Project Structure and Architecture

Natalie is an ahead-of-time Ruby implementation with a Rust runtime.

- `bin/natalie`: host Ruby compiler CLI; `bin/nat`: self-hosted compiler after bootstrapping.
- `lib/natalie/compiler/`: compiler passes, instructions, and the LLVM backend. Instructions implement `generate_llvm`.
- `lib/natalie/compiler/native_build.rb` and `native_build/`: platform settings, native source rendering, linking, and package flags. Keep these utilities independent of Ruby code generation.
- `src/`: the Rust runtime (`*.rs`), its C platform helpers (`*.c`), and the built-in Ruby files (`*.rb`); `include/`: headers for the C helpers.
- `lib/`: Ruby standard-library implementations; `ext/`: bundled dependencies.
- `spec/`: imported ruby/spec conformance tests; `test/`: Natalie-specific tests and host Ruby integration tests.
- `examples/`: sample programs and assets; `tools/`: development utilities; `build/`: generated artifacts.
