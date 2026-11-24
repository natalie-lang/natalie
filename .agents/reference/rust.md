# Rust Runtime

The compiler is written in Ruby and generates LLVM IR. Port native runtime
behavior one operation at a time, using the existing binding and `Env *` where a
Ruby method already has them. Keep the ported builtin's control flow in Rust and
adapt calls into services still implemented in C++ at the boundary.

## Build and layout

- `src/rust_runtime.rs` is the root of the `no_std` runtime crate that Rake
  compiles with `rustc` as part of the normal build. Declare new Rust modules
  there and include their source files in the Rust object's prerequisites in
  `Rakefile`.
- The shared bridge lives in `src/rust_runtime.cpp` and
  `include/natalie/rust_runtime.hpp`. For method-specific adapters, follow
  `kernel_tap`, `array_drop_while`, and `kernel_loop` in `src/`.
- Keep operations that require the Rust standard library or panic machinery
  out of the current object-only build. Verify both debug and optimized
  object generation when adding code that can introduce a library dependency.

## Values, calls, and exits

- Use the existing tagged machine-word representation over the C ABI.
  Pack and unpack C++ `Value` with `nat_llvm_pack` and `nat_llvm_unpack`.
  Pass `Env *`, `Block *`, and heap objects as opaque handles.
- Keep raw pointer operations in small ABI adapters and document the caller's
  responsibility for handle lifetimes and writable output storage. Reuse the
  Rust block wrapper to invoke a Ruby block with zero or one positional argument.
- Use `RubyResult` for Rust operations that can raise or exit non-locally. Use
  `?` to propagate an exit and match it when the Ruby operation should handle
  it. The shared C++ capture helper turns exceptions into a status and payload
  before returning to Rust. The C++ caller can resume unwinding with `Rust::unwrap`
  after Rust returns. Preserve the original exception or jump payload so Ruby
  code can still observe exception identity and jump destinations. The C++
  runtime carries some internal jumps as `ExceptionObject` pointers. Preserve
  that representation while the C++ caller still needs it.
- Use the existing conservative GC, which scans the native stacks and saved
  registers of Natalie-managed threads. When borrowing an object's memory
  across a possible collection, keep its owner reachable. A Ruby callback can
  mutate the objects passed into it. Read their current state after the callback
  and avoid keeping a native borrow of mutable storage across it.

## Verification

Run `nix develop -c bundle exec rake build bootstrap`. Run the affected
ruby/spec files with both `bin/natalie` and `bin/nat`. When changing the shared
callback path, include coverage for normal return values, exceptions,
`ensure`, and non-local exits as applicable. Add Natalie-specific regressions
under `test/natalie/`.
