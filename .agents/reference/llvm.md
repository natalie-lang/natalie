# LLVM Backend

## Core Files

- `lib/natalie/compiler/backends/llvm_backend.rb`: compiler integration and linking.
- `lib/natalie/compiler/backends/llvm_backend/ir.rb`: LLVM IR generation.
- `lib/natalie/compiler/backends/llvm_backend/native.rb` and `native_ffi.rb`:
  LLVM C API bindings for MRI (Fiddle) and for the self-hosted compiler (libffi).
- `lib/natalie/compiler/backends/llvm_backend/units.rb` and `build_cache.rb`:
  separate compilation units and cached artifacts.
- `lib/natalie/compiler/instructions/`: each instruction's `generate_llvm`.
  Keep instruction-specific generation there.
- `src/llvm_runtime.rs`: the `nat_llvm_*` entry points compiled code calls.
- `test/ruby/compiler_test.rb`, `build_dir_test.rb`, `debug_info_test.rb`:
  compiler regressions, part of the normal test suite.

## Build and Run

The normal build compiles the builtin Ruby files into the runtime and builds
the REPL's compiler library. Development builds use a shared LLVM 16 or newer.
`nix develop` sets `NAT_LLVM_LIBRARY` to it. Compiled programs don't load LLVM.

Linux and macOS installs and release archives statically link LLVM's native
target, IR reader and optimization passes into the compiler. Set
`LLVM_CONFIG` to the matching `llvm-config` when building with a versioned
LLVM toolchain. It must have static archives and the development libraries
listed by `--link-static --system-libs`. The installed compiler resolves its
LLVM C API through `FFI::Library::CURRENT_PROCESS`. An explicit
`NAT_LLVM_LIBRARY` still wins.

Installed Linux and macOS compilers run the REPL in process. On macOS,
ordinary scripts link against the shared runtime (`libnatalie_base.dylib`).
The linker finds the runtime by its `SOEXT` suffix (`.dylib`), while Ruby
extensions use `DLEXT` (`.bundle`).

Use `NAT_CONFIG_CC` at build time to configure a default compiler driver.
An explicit runtime `CC` takes precedence. The default is `cc`.

```sh
ruby exe/natalie script.rb                 # run stage 0 under MRI
rake stage1                                # build the compiler under MRI
rake stage2                                # rebuild with stage 1
bin/natalie script.rb                      # compile and run
bin/natalie -c program script.rb           # produce an executable
rake build_release test
```

Inspecting output:

- `--emit-llvm` writes IR without invoking the C compiler.
- `-d code` prints generated IR and native sidecar sources; `-d S` prints assembly.
- `--keep-source` keeps intermediate files and prints their paths.

Release builds run LLVM's `default<O3>` pipeline. Debug and sanitized builds
stay unoptimized and emit DWARF with Ruby file, line, and method names; on
macOS, persistent debug outputs get a `.dSYM` bundle. LLVM can promote
uncaptured locals to registers. Each assignment also writes a volatile stack
slot so the conservative collector can find the current value.

For sanitized builds, build the runtime in sanitized mode first. Only
`NAT_SANITIZE_FLAG_VALUE=address` is supported. CI runs `rake test_asan_smoke`
to check LLVM instrumentation and compile a gem-free fiber and GC test with the
MRI-hosted compiler. Run `rake test_asan` for the broader tests
covering generated Ruby code and native libraries.

## Cached Builds

Release builds automatically reuse native objects keyed by LLVM IR and target
identity. Installed release compilers also cache linked CLI programs and
runtime eval libraries. A linked hit checks the source digests, resolution
of both present and absent load candidates, and RubyGems selections before
copying the binary into a private temporary file. Runtime arguments and
binding values come from the current invocation. Eval keys include the
captured slot layout, source location, encoding and load path.

For `bundler/setup`, a linked hit runs Bundler again to verify the selected
specifications. Deterministic code macros can declare file inputs with
`call.expand_ruby(..., inputs: { absolute_path => contents })`. Use `inputs: {}`
when only the arguments and macro code determine the expansion.

Explicit `-c` output, compile-time load path changes, macros without declared
inputs and external native extensions bypass the linked cache. They can
still reuse native objects. Use `--cache-info` to inspect usage,
`--clear-cache` to clear the automatic cache, and `--no-cache` or
`NAT_NO_CACHE=1` to bypass it. `NAT_VERBOSE=1` reports reuse.

Both kinds of entry live under `natalie/objects` in `XDG_CACHE_HOME`, defaulting to
`~/Library/Caches` on macOS and `~/.cache` elsewhere. When adding objects,
the compiler evicts least recently used entries to stay within 5 GiB and
leave 10 GiB free. Explicit build directories are managed separately.

`--build-dir=DIR` compiles each required Ruby file to its own LLVM module and
object under `DIR/llvm/`, keyed by IR, LLVM identity, and build mode. C
extension objects also track compiler flags and included headers; Rust
extension objects are cached under `DIR/rust_extensions/`. Each build
regenerates IR to validate the cache and relinks the output. A per-program lock
protects concurrent builds. `--build-quietly` suppresses progress, and
`NAT_VERBOSE=1` reports reused objects.

## REPL

`rake libnat` builds the compiler library; `bin/natalie` with no
script starts the REPL. Each input compiles to a shared library with an `EVAL`
entry point. Inputs share a growing local-variable vector, so earlier locals
and closure captures persist. `test/ruby/repl_test.rb` covers it.

## Objects and Shared Libraries

`--compilation-type=object -c widgets.rb.o` produces a relocatable object, and
`--compilation-type=shared-object -c widgets.so` a shared library. Both export

```c
int nat_init_<name>(void *env, uint64_t self, uint64_t *outcome);
```

It returns 0 on success and writes the file's final value, or the exception,
to `outcome`. A shared library runs inside the caller's Natalie runtime; it has
no `main`. Initializers preserve the caller's `$0` and support explicit returns
and `ensure`. Generated symbols are local or namespaced per output, and
non-local returns target live invocations. Compiler-local jumps use private
tokens, so several outputs can load into one process. Keep a library loaded
while its methods, closures, or literal caches are reachable. Rust and C extensions link into the output; two relocatable
objects carrying the same extension will clash if linked together.

## Runtime Semantics

Every generated Ruby function, including blocks, methods, rescue and
ensure callbacks, class bodies, and loaded files, returns a `Status` and writes
a payload. Each consumer handles the exits that target it and propagates the
rest:

- Blocks consume their own `next` and `redo`. A non-local `return` targets the
  method, lambda, or file invocation the block captured.
- Ordinary loops use LLVM branches for `break`, `next`, and `redo` and check
  for interrupts on each iteration. Loops containing callback regions use
  checked exits so intervening `ensure` bodies run before the jump.
- The rescue driver in `src/llvm_runtime.rs` selects handlers, keeps the
  pending exit through cleanup, supports `retry`, and restores `$!` on exit.
- A loaded file's own `return` counts as a successful require; a failed
  require rolls back its feature registration.
- `defined?` treats a Ruby exception as undefined and propagates other exits.
- `/o` regexps and other literal caches initialize once, under a guard; an exit
  leaves the site available for another attempt.

Autoload is static: bare `autoload` calls with constant names and paths the
compiler can resolve. The constant holds a loader block until lookup triggers
it, and a failed load resets so it can retry. Dynamic `Module#autoload` calls
aren't supported.

An executable's `main` calls `nat_rust_main` (`src/top_level.rs`), which builds
the runtime, runs the builtin Ruby files, sets `ARGV`, runs the program, and
exits. An uncaught exception runs `at_exit` handlers with `$!` set before it's
reported.

## Running Spec Selections

Run specs with bounded parallelism and per-file deadlines:

```sh
ruby tools/llvm_spec_runner.rb --jobs=4 --timeout=120 \
  --build-dir=build/spec-cache \
  --report=build/llvm-spec-results.json 'spec/language/*_spec.rb'
```

The runner sets `NAT_BINARY` for `ruby_exe` children and records each file's
exit status, output, and example counts in the JSON report. Only successful,
nonempty files count toward `passed_examples`.
