# LLVM Backend

## Core Files

- `lib/natalie/compiler/backends/llvm_backend.rb`: compiler integration and linking.
- `lib/natalie/compiler/backends/llvm_backend/ir.rb`: shared LLVM emission state and function generation.
- `lib/natalie/compiler/backends/llvm_backend/native.rb`: LLVM C API bindings and object emission.
- `lib/natalie/compiler/backends/llvm_backend/native_ffi.rb`: LLVM bindings for the self-hosted compiler.
- `lib/natalie/compiler/backends/llvm_backend/native_extensions.rb`: C++ extension objects and ABI wrappers.
- `lib/natalie/compiler/backends/llvm_backend/units.rb` and `build_cache.rb`: separate Ruby compilation units and cached artifacts.
- `lib/natalie/compiler/instructions/`: instruction-specific `generate_llvm` methods.
- `tools/llvm_runtime.cpp` and `include/natalie/llvm_runtime.hpp`: precompiled runtime bridge.
- `src/constant.cpp` and `include/natalie/constant.hpp`: deferred autoload callbacks and their GC roots.
- `test/ruby/compiler_test.rb`, `build_dir_test.rb`, and `debug_info_test.rb`: compiler integration regressions, included in the normal test suite.
- `examples/llvm_poc.rb`: supported-feature example.

Keep instruction-specific generation in the instruction classes. Format the bridge
explicitly with `clang-format` when editing it.

## Build and Run

The normal build compiles runtime Ruby files with LLVM and includes the runtime
bridge in Natalie's runtime libraries. It also builds the executable startup
object. The REPL compiler library and `rake bootstrap` compiler executable are
also compiled with LLVM. The CLI, compiler API, compile-time load-path helpers,
and REPL use LLVM. The former C++ Ruby-code backend has been removed.
After building Natalie, run a script:

```sh
bin/natalie examples/llvm_poc.rb
bundle exec rake test
```

Runtime Ruby objects use the persistent `build/runtime` cache. Besides reusing
compiled units, this retains the original LLVM and native objects needed by
macOS debug maps when runtime units are combined into relocatable objects.

LLVM 16 or newer must be available as a shared library. Set `NAT_LLVM_LIBRARY`
to its path if it cannot be found automatically (`nix develop` sets this).
Use `--emit-llvm` to inspect IR, or `--backend=llvm -c program script.rb` to
produce an executable. Script compilation emits LLVM object code and links
precompiled runtime objects. Ruby bodies stay in LLVM. Programs using native
extensions or inline C++ macros additionally compile a separate C++ object with
the native sources and registration/call wrappers. Pure Ruby executables still use
the C++ driver only for linking.

The self-hosted compiler also supports LLVM:

```sh
bundle exec rake bootstrap llvm_runtime
bin/nat --backend=llvm examples/llvm_poc.rb
bundle exec rake test_self_hosted
```

MRI uses Fiddle to call the LLVM C API; `bin/nat` uses Natalie's existing
libffi bindings. Both use the same IR generator, object emitter, native
extension support, and build cache. Building the runtime and bootstrapping the
compiler require the shared LLVM library. Ordinary compiled programs use native
object code and do not load LLVM unless they invoke the LLVM compiler themselves.
The normal and self-hosted test tasks include compiler, build-cache, debug-info,
and spec-runner regressions. CLI tests use the shared `NAT_BINARY` selection;
compiler API and direct malformed-IR unit tests run under MRI.
A compiled fixture also checks parser, verifier, and object-emission errors and
recovery through Natalie's FFI adapter.

Use `-d code` to print generated LLVM IR and any native sidecar sources.
`--keep-source` retains intermediate source files and prints their paths;
cached builds retain IR in their build directory. `-d S` emits and prints assembly
for each Ruby compilation unit and any native sidecar.

Debug and sanitized builds emit DWARF with Ruby filenames, line numbers, method
names, and native callback parameters. Methods, blocks, required files, and
rescue/ensure callbacks retain their source positions. Pass1 records positions
on existing instructions, and instruction replacements inherit them.
On macOS, persistent debug executables and shared libraries receive a `.dSYM`
bundle before temporary input objects are removed. Debugger launches also retain
symbols until the debugger exits, then remove the temporary target and bundle.
Ordinary compile-and-run commands skip bundle generation. Ruby local-variable
presentation is not yet implemented.

Uncached macOS debug object output retains its LLVM and native inputs in
`OUTPUT.objects`; keep that directory until the final executable's debug bundle
is created. Cached object output uses its existing build directory instead.

Release builds run LLVM's `default<O3>` optimization pipeline and use aggressive
target code generation. Debug and sanitized builds retain unoptimized LLVM
code. Build mode participates in the object cache key. Volatile stack roots
keep Ruby values visible to the conservative collector through optimization.
Uncaptured locals use volatile stack slots in functions without shared local
regions. Captured locals, REPL inputs, and functions containing exception,
loop, once, definedness, or flip-flop regions keep their environment storage.
The lower-level `Native` emitter accepts `build: 'release'` to select the same
pipeline; its default remains unoptimized.

Sanitized builds instrument LLVM functions with AddressSanitizer as well as
instrumenting native sidecars. Build the runtime and bridge in sanitized mode
before running sanitized programs. `NAT_SANITIZE_FLAG_VALUE=address` is supported;
other sanitizer selections currently report a compile error for LLVM output.
`bundle exec rake test_asan` also checks that instrumentation detects an
invalid LLVM stack write and accepts a valid one. The sanitizer suite needs
a compatible C++ AddressSanitizer runtime in addition to the shared LLVM library.

## REPL

Build the compiler library and LLVM bridge, then start the REPL without a script:

```sh
bundle exec rake libnat llvm_runtime
bin/natalie --backend=llvm
NAT_REPL_TEST_BACKEND=llvm bundle exec ruby test/ruby/repl_test.rb
```

The CLI passes its backend selection to the running REPL. Each input compiles to
an LLVM shared library exposing the REPL `EVAL` entrypoint.
Inputs share a growing local-variable vector, preserving earlier values and
closure captures. Native extension initializers run before evaluating the input.
The LLVM test task includes the shared REPL regression tests; the ordinary Ruby
test suite runs those tests with the default backend. Set `NAT_REPL_TEST_BACKEND`
to choose a backend explicitly.

## Cached Builds

Use `--build-dir` for separate compilation and reusable object files:

```sh
bin/natalie --backend=llvm --build-dir=build/my-program program.rb
```

Each required Ruby file has its own LLVM module and object. File entrypoints and
file-return tokens cross object boundaries; methods, closures, literal caches,
and other jump tokens stay private to their module. Native extension wrappers
use stable per-file names, and their C++ code is cached in a separate object.

Artifacts live under `BUILD_DIR/llvm/`, grouped by the main source path and
output mode. The cache retains `.ll`, `.o`, native `.cpp`/`.d`, and fingerprint
manifests. Ruby objects are rebuilt when their IR or LLVM toolchain identity
changes. Native objects also track compiler flags, compiler identity, and
transitive project header dependencies using content fingerprints. Executable,
combined object, and shared-library output all support the cache.

Each build regenerates IR to validate cache keys and relinks the output.
Atomic replacements and a persistent per-program lock protect concurrent
builders. `--build-quietly` suppresses build progress; `NAT_VERBOSE=1` reports
reused objects when progress is enabled. LLVM artifacts have their own namespace
inside the build directory.

## Supported Features and Boundaries

The backend supports literals (including rational and complex numbers), arrays,
hashes, ranges, conditionals,
short-circuit expressions, case matching, string interpolation, regexp literals
and interpolation (including `/o`), capture access, flip-flops, encoded strings,
frozen literal identity, while loops, local/global/instance/class variables,
constants, `defined?` probes, classes/modules and singleton classes, method/global
aliases, `undef`, `super`,
methods with positional/default/rest and keyword arguments, parameter metadata,
blocks and lambdas, captured locals, anonymous argument/block forwarding, splat
calls and yields, rescue/ensure/retry, loop and block jumps, non-local and
top-level returns, and statically resolved Ruby
`require`, `require_relative`, `load`, and autoload registration. Escaping closures share locals through
Natalie's existing GC-managed environments.

## Native Extensions

`require 'extension.cpp'` uses Natalie's existing extension convention:
`init_extension(Env *, Value)` plus inline macros such as `__bind_method__`.
The sidecar object uses `NativeBuild::NativeCall` for these macros and
`NativeBuild::SourceFile` for compilation flags and diagnostics. The native
renderer accepts only explicit native macros; it does not load or invoke the
retired C++ Ruby backend. Initialization runs before the LLVM entrypoint's Ruby instructions.

LLVM calls generated `extern "C"` wrappers using tagged machine words and
pointers. C++ `Value`, `Args`, and method-function calling conventions stay
inside C++. Native methods can call back into LLVM blocks through the existing
runtime bridge. Object-file output combines the LLVM and native objects into a
single relocatable object using the C++ driver; executable output links them
separately. `--emit-llvm` does not invoke the C++ compiler, but its IR references
the sidecar when one is needed.

The existing generator handles method/static-method bindings, allocation hooks,
constants, native method definitions, function declarations/calls, and compile/link
flags. Top-level inline declarations are supported. Scoped `__inline__` code is
retired. Use explicit native helper calls or native method
definitions instead; see [Native code](native-code.md).

Tests include a native extension fixture, C++-to-LLVM block callbacks, linking a
combined object, and using the actual `tempfile.cpp` implementation directly.
The full Ruby `tempfile` library is also exercised through `Tempfile.create`.

## Shared Libraries

Relocatable object output (`--compilation-type=object -c widgets.rb.o`) exports
the runtime C++ `Value init_<object_name>(Env *, Value)` initializer ABI. A small C++ shim adapts this ABI to the LLVM entrypoint, even for
pure Ruby objects. Link the resulting object with the LLVM runtime bridge and
Natalie's runtime. Each object's LLVM entrypoints, native wrappers, and required
file symbols have an output-specific namespace, allowing multiple objects to
link together. Initializers preserve the caller's `$0`, return their final Ruby
value, and support explicit returns and `ensure`.

`--emit-llvm` still emits IR without invoking a C++ compiler. The lower-level
`Native#emit_object` API can turn that IR into a raw LLVM object without C++, but
that raw object does not include the C++ initializer shim.

Compile a shared library:

```sh
bin/natalie --backend=llvm --compilation-type=shared-object \
  -c build/widgets.so widgets.rb
```

The library exports the existing C++ `Value init_widgets(Env *, Value)` entrypoint
for this output path. It runs inside the calling process's Natalie runtime;
it does not create a runtime or contain an executable `main`. A small C++ shim
preserves the runtime's `Value` calling convention while Ruby bodies remain in
LLVM. The link includes the LLVM bridge and uses shared-library flags
automatically. Native extensions and their initialization are also supported.

Initialization preserves the caller's `$0` and returns the final expression
value, matching the C++ initializer ABI. Explicit Ruby returns and exceptions,
including `ensure`, also cross this boundary. Generated LLVM
functions and native wrappers are local or hidden so multiple libraries can
be loaded into the same process. Non-local jumps use private address tokens
so independently compiled libraries cannot catch each other's returns or breaks.
Keep libraries loaded while their Ruby
methods, closures, or literal caches remain reachable. Add an explicit `extern "C"` wrapper when exposing initialization through FFI
rather than linking to the C++ entrypoint directly.

Integration tests load two libraries into LLVM hosts and exercise
native extension callbacks, GC, return values, exception propagation, and `$0`.

## Runtime Semantics

Adapter-only environments do not add Ruby block scopes to backtraces. Captured
top-level closures retain their `<main>` source scope, and `at_exit` backtraces
omit the script frame that has already finished.

Exception bodies and handlers compile to LLVM callbacks that share their caller's
environment. Rescue and ensure bodies and handlers return a status and payload.
Sends, `super`, yields, and non-local jumps in those callbacks return exits
through that ABI. The driver in `src/llvm_runtime.rs` selects handlers,
preserves the pending exit through cleanup, and restores `$!` on scope exit.
A rescue region can restart its body when the retry target matches, including
after an intervening ensure. The C++ bridge catches exceptions from legacy
callbacks and resumes native unwinding after Rust returns.
Native exceptions run Ruby ensure handlers while the bridge holds the
pending exception. A cleanup exit can replace it. Ruby rescue clauses
match Ruby exceptions, and native exits leave the active `$!` in place.

All generated Ruby bodies use the status-and-payload ABI. The
block adapter consumes matching `next` and `redo` outcomes. Checked yields and
Rust builtins receive other exits directly, and legacy callers use the
value-and-unwind adapter. Method dispatch consumes matching return outcomes,
including for aliases and methods defined from a Ruby block. Checked sends
and `super` preserve remaining Ruby exits through dispatch, including
`method_missing` for sends. Native methods can still unwind into the checked
call adapter.

Loop bodies and conditions return checked outcomes. Rust classifies jumps
that target the current loop after intervening ensure handlers run. LLVM
branches for matching jumps and propagates the remaining Ruby exits.

The main Ruby file returns checked outcomes for executables, relocatable and
shared objects, and REPL snippets. The entry adapter returns normal values
and matching top-level return values to the caller and resumes unwinding for
other exits. Required and loaded file bodies also return checked outcomes.
Rust identifies a return that belongs to the file being loaded. The loader
keeps the feature registered on success and rolls it back before propagating
a failed require.

Class, module, and singleton-class bodies return checked outcomes from their
lexical environments. Nested definitions carry their callbacks directly and
propagate exits to the surrounding frame.

Literal caches live in the shared runtime, with GC roots and a recursive guard.
`/o` interpolation returns a checked outcome and caches only successful
initialization. An exit leaves the site available for another attempt. The
guard serializes concurrent initialization.

Ruby `defined?` probes return checked outcomes. Rust treats a Ruby exception
as an undefined result and propagates other exits, including `throw`.

Autoload uses compile-time restrictions: bare
`autoload` calls with statically resolvable constant names and paths. The
constant holds a GC-traced checked loader block until lookup triggers the
compiled file. Literal lookup and `Module#const_get` trigger loading. If
executing the file raises, the registration and failed require state are
reset so the file can be retried. Loaded-file returns count as successful
requires. Explicit `load` leaves require's feature state intact.
Dynamic runtime `Module#autoload` calls remain outside this static macro path.

`--profile-app` and `--print-objects` use the shared native startup generator
with the runtime's native instrumentation. A configured startup
object is compiled only when these options are requested; ordinary executables
reuse the prebuilt startup object. Cached builds keep the configured startup in
`entrypoint.o`, independently of native extensions in `native.o`.

The normal ruby/spec runner now works for the unmodified
`spec/core/nil/nil_spec.rb`:

```sh
bin/natalie --backend=llvm spec/core/nil/nil_spec.rb
# 1 spec(s) passed.
bin/natalie --backend=llvm spec/language/keyword_arguments_spec.rb
# 22 spec(s) passed; 8 existing skips.
```

This compiles the shared helpers and their Ruby/native dependencies through the
LLVM and native-extension paths. The LLVM integration tests also verify that an
assertion failure is reported as a failed spec with exit status 1. This proves a
real runner path, not general ruby/spec conformance; other specs can still use
unsupported instructions or encounter incomplete behavior.

## Running Spec Selections

Run unchanged specs with bounded parallelism and per-file compile/run deadlines:

```sh
bundle exec ruby tools/llvm_spec_runner.rb --jobs=4 --timeout=120 \
  --build-dir=build/spec-cache \
  --report=build/llvm-spec-results.json 'spec/language/*_spec.rb'
```

The runner sets `NAT_BINARY` for `ruby_exe` children, applies the build directory
and deadlines, and records exit status, signals, timeouts, output, and example
counts in JSON. Only successful, nonempty files contribute to `passed_examples`.
Empty files and failures are reported separately. Existing `NATFIXME` skips
remain distinct from passing examples.

Before removing the C++ backend, all 65 language files matched between the two
backends on 2,319 active passing examples. The expected-passing C++ suite also
passed 3,044 tests and 6,305 assertions against the LLVM-built Ruby runtime.
