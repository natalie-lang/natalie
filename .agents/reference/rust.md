# Rust Runtime

The compiler is written in Ruby and generates LLVM IR. Port native runtime
behavior one operation at a time, using the existing binding and `Env *` where a
Ruby method already has them. Keep the ported builtin's control flow in Rust and
adapt calls into services still implemented in C++ at the boundary.

## Migration roadmap

Every design decision in Natalie is open to revision, including decisions made
during this port. Carry the current design forward while it serves us. Revisit
it when there is a concrete reason to change it, such as a correctness issue,
simpler ownership or maintenance, or a bottleneck identified by profiling.
Explain how the proposed change addresses that need and earns its cost.
Preserve observable Ruby behavior unless the change deliberately corrects it.

The first three ports exercise success, propagation, and handling of Ruby
control flow. `Kernel#tap` calls a Ruby block and returns its receiver.
`Array#drop_while` makes repeated calls and uses the returned values.
`Kernel#loop` handles `StopIteration` in Rust and propagates other exits.
Continue in vertical slices that run through the normal build and exercise
the next runtime capability. Replace C++ implementations as their owning
subsystems move.

1. **Grow the builtin interface with real ports.** `Array#map` adds a
   Ruby result array that survives repeated block calls and stores their
   returned values. `Array#minmax` exercises two-argument block calls and Ruby
   comparisons. Keep C++ allocation and storage behind narrow operations
   and reuse the current `Env *` and block adapter. Let subsequent ports drive
   support for richer argument lists, Ruby method sends, and value conversions.
   For those calls, pass tagged argument words, a count, and keyword metadata
   across the C ABI. Construct C++ `Args` in the bridge while C++ owns dispatch.
   Check for GC during a block call and for an exit after some elements have
   already been processed.

2. **Carry explicit outcomes through compiled Ruby frames.** Start with a
   compiled Ruby method that calls a Rust builtin, which calls a Ruby block
   that exits through an `ensure`. Then widen the checked path to method
   sends, yields, and other operations that can raise or jump. The Ruby
   compiler emits the branches that propagate an outcome or handle it at
   its destination. Use a C-compatible status and payload at the ABI
   and `RubyResult` inside Rust. Keep C++ adapters on legacy call paths during
   the transition. Cover `rescue`, `ensure`, `retry`, `$!`, `throw`, and
   non-local returns and breaks, including when an `ensure` replaces the
   pending exit. Measure the cost of the success-path check on representative
   Ruby calls before settling on a return layout.

3. **Move Ruby values and dispatch in coherent pieces.** Give the tagged
   `Value` a Rust representation and port the argument, environment, method,
   and block operations alongside the call paths that use them. Keep `Env` as
   the runtime context. Move object, class, and module behavior in slices
   that preserve method lookup, visibility, keywords, closure capture, and
   backtraces. Keep C++ object layouts opaque to Rust while C++ owns them.
   Fold native method registration and LLVM bridge entry points into the
   Rust runtime as their implementations move.

   Port `Args` initially as an indexed frame into the fiber's existing traced
   argument stack. Preserve the current range, the original range used by
   implicit `super`, and the keyword metadata. Restore the previous stack
   length with `Drop` so cleanup also runs when a Ruby exit propagates. Keep
   offsets across Ruby callbacks, since nested calls can grow the backing
   buffer. Preserve tracing of arguments on suspended fibers. Revisit the
   backing representation if profiling points to a reason to change it, or if
   the port exposes a correctness or ownership problem a different layout
   would solve.

4. **Move heap ownership and tracing together.** Keep the existing collector
   during the mixed-runtime phase. Move allocation, object layout, child
   tracing, and destruction with an object family whose ownership is well
   understood. Keep conservative stack and register scanning as the rooting
   model and preserve the thread and fiber stack boundaries it relies on.
   Validate mixed-runtime tracing before moving more object families, then
   port the collector when Rust can own tracing and sweeping. Run GC stress
   and exercise callbacks and suspended threads or fibers in optimized builds.

   Cells have no vtable. `Cell` stores a `CellKind` (one per non-Object cell
   class, and `Object` for every object), and `src/cell_dispatch.cpp` maps a
   cell to its concrete class: by kind, then for objects by `ObjectType`, with
   `ClassData::iclass` telling an IClassObject from a ClassObject. The
   collector destroys, traces, and inspects cells through
   `cell_destroy`/`cell_visit_children`/`cell_is_collectible`/`cell_is_large`/
   `cell_dbg_inspect`. A new cell class needs a `CellKind` (or an
   `ObjectType`) and a case there. Non-object cells whose layout Rust owns
   (every kind but GlobalEnv: Backtrace, Block, Constant, Env,
   GlobalVariableInfo, HashKey, LexicalScope, LocalVariables, Method,
   ThrowCatchException) are traced and
   released by `nat_rust_trace_rust_cell`/`nat_rust_drop_rust_cell` in
   `src/gc.rs` before the C++ switch runs; their C++ classes have no
   destructor or `visit_children` of their own. Object cells are traced there
   too (`trace_object_cell`: the header, module and class tables, then the
   type's payload), except fibers and threads, which scan their stacks, and
   VoidP objects, whose visit callback is a C++ function. `drop_object_cell`
   releases every object but fibers and threads the same way (payload,
   module tables, header), so ModuleObject has no C++ destructor. Object and Module methods that used to be
   virtual (`cvar_get_maybe`, `to_proc`, `methods_table`, `superclass`, ...)
   dispatch on type in their base implementations. Freshly allocated cells
   are zeroed, so a collection during construction sees null fields or
   `ObjectType::Collected` and skips them. With no vtable, cell layouts are
   plain data that Rust can describe once a family moves.

   Rust reads object headers and state blocks directly: `ObjectData` sits at
   offset 8 in every object (checked in `Object::Object`), and per-class
   state blocks (`TimeState`, `IoState`, the module ancestry, ...) are read
   at offsets listed in `src/object_layout.cpp`, whose `static_assert`s
   (with `friend struct ObjectLayout;` in each class) fail the build if a
   C++ layout change moves one. Prefer this over adding a C++ accessor.
   `crate::env::StackEnv` is an `Env` on the Rust stack with the C++ layout;
   `Kernel#catch` runs its block in one.

   Rust owns the layout of these object families, and they have no C++
   class: Float, Regexp, IO, File, Exception, Encoding, Symbol, Hash, Array,
   String, Complex, Rational, Range, Enumerator::ArithmeticSequence, Proc,
   native data (VoidP), Method, UnboundMethod, MatchData, IO::Buffer,
   Encoding::Converter, Binding, File::Stat, Random, Time, Dir, ThreadGroup,
   Thread::Mutex, and Thread::Backtrace::Location. Plain objects (Object,
   and the Enumerator cells that are plain objects) come from
   `nat_rust_allocate_zeroed_object` too. For each family:
   - Rust allocates it with `object::allocate_object` (which calls
     `Heap::allocate` and initializes the header) and writes its payload
     after the 48-byte header.
   - Rust exports the `allocate` and copy entries for object.cpp's tables
     (`nat_rust_construct_*`, `nat_rust_copy_*`).
   - cell_dispatch.cpp lists the type in `has_rust_payload`, treats the
     header as a plain Object, and calls `nat_rust_trace_object_payload` and
     `nat_rust_drop_object_payload`, which switch on the type in
     src/object.rs.
   - C++ that still needs one uses free functions such as `float_new`,
     `proc_block`, and `regexp_compiled` in the family's header.
   - Classes that C++ creates take a `BuiltinClass` (object.rs, value.cpp).

   `ExceptionObject` survives only as a field-less C++ handle class, because
   native code throws and catches `ExceptionObject *`; its methods read the
   Rust `ExceptionData` through `nat_rust_exception_data`. `EncodingObject`
   is a field-less handle too: Rust stores the encoding number, and names
   come from `ENCODING_NAMES` (`nat_rust_encoding_name_at`). The table of
   Encoding objects and the default encodings are Rust statics too
   (`nat_rust_encoding_object`, `nat_rust_encoding_default`), which
   `EncodingObject::get` and `default_external` etc. call. `SymbolObject`
   is the third handle: Rust's `SymbolData` stores the name in a
   `StringBuffer`; `SymbolObject::string()` returns a copy and `view()` reads
   it in place.
   `HashObject` is a handle over Rust's `HashData` (mirrored as `HashData` in
   hash_object.hpp); its C++ methods stay for now and reach the fields
   through `data()`. `ArrayObject` works the same way over the
   `ArrayStorage` that follows the header (`storage()`), and `StringObject`
   over `StringObject::Data`: a Rust `StringBuffer` (src/string_buffer.rs,
   mirrored in string_buffer.hpp; malloc'd bytes with a trailing NUL) plus
   encoding, chilled state, validity, and `associated` (the Strings a
   `pack("p")` took addresses of, traced by the GC and copied by dup/clone;
   MRI keeps these in a hidden ivar). `StringObject::string()` returns a
   TM::String copy; read in place with `c_str()`/`length()` or `view()`.
   EncodingObject's byte operations take a `StringView` for that reason.
   Dropping a String frees its bytes from Rust.

   `Method` cells are handles too: `nat_rust_allocate_method` (src/method.rs)
   allocates a zeroed `MethodData` after the cell header (offset 8, mirrored
   as `Method::Data`), and `method_from_function`, `method_from_block`, and
   `method_from_other` in src/method.rs fill it in for native methods,
   `define_method` with a block, and copies. The name and file are
   `StringBuffer`s (`file()` is null when there's none), released by
   `nat_rust_drop_rust_cell`. `Method::call` and `Block::run_checked` are
   thin wrappers over `nat_rust_call_method` and `nat_rust_run_block_checked`:
   Rust checks arity, builds the frame as a `StackEnv` on its own stack, and
   calls checked bodies directly (`Value` is trivially copyable, so it passes
   like a `u64`). Unchecked C++ bodies, which can throw, go through the C++
   trampoline `nat_rust_call_native_method_fn`, which captures exceptions.
   `Block` works the same way (`nat_rust_allocate_block`, `BlockData`,
   `Block::Data`); `BlockReferences` stays first, at offset 8. Mirrored C++
   enums need an explicit `: uint8_t` base to match a Rust `u8`, and
   object_layout.cpp checks both `Data` sizes: an oversized C++ mirror
   writes past the heap slot and corrupts the next free-list node.
   `GlobalEnv` is a handle as well: `nat_rust_global_env()` (src/global_env.rs)
   allocates the singleton on first use, `GlobalEnv::the()` returns it, and
   Rust reads and writes its fields through `global_env_data()` (the builtin
   class pointers, main object and env, `rescued`, `verbose`, the method
   cache version, and top-level visibility).

   Modules, classes, and IClasses have no C++ fields either, but C++ still
   initializes and destroys their payloads. Rust allocates them with a
   zeroed payload (`nat_rust_allocate_zeroed_object`). The payload is
   `ModuleData`, then `Rust::ClassData` for classes, then Rust's `IClassData`
   for IClasses. `ModuleObject::create`/`ClassObject::create` fill it in, and
   `~ModuleObject` and the `visit_children` methods still run through
   cell_dispatch.cpp.
   `src/module_object.rs` mirrors `ModuleData` and reads its tables
   through `nat_rust_constant_owner`, because an IClass shares the wrapped
   module's constants, methods, and class variables. Keep that redirection
   for any new table read. `nat_rust_method_definition_defaults` prefers
   the current fiber's innermost `module_eval` scope for the module over the
   module's own defaults.

   `FiberObject` keeps its fields in `FiberObject::Data` after the object
   header: Rust allocates the zeroed payload (`nat_rust_allocate_zeroed_object`),
   C++ placement-constructs `Data` in it and destroys it in `~FiberObject`.
   Rust mirrors `Data` as `FiberData`, which object_layout.cpp checks. The
   ASan fields are always present so the layout doesn't change with the
   build mode.

   `ThreadObject` works the same way with `ThreadObject::Data`. Native threads
   start with `pthread_create` (no `std::thread`); its argument list and held
   mutexes are `ArrayStorage`s. `terminal_exception` sits right after the
   block so Rust can read it at a fixed offset on every platform. The
   pthread mutexes, condition variable, and mach port stay last because their
   sizes depend on the platform. `src/thread_object.rs` mirrors the
   platform-independent prefix as `ThreadData` and reads status, group,
   attributes, the sleeping flag, and the current fiber directly. The thread
   list (`nat_rust_thread_registry`) and the wake pipe are Rust statics.

   `Env` is still constructed in C++, but Rust reads its fields at fixed
   offsets (`EnvData` in `src/env.rs`: references, file, line, transparency).
   `LocalVariables` cells are allocated by Rust
   (`nat_rust_allocate_local_variables`) and still destroyed and traced
   through cell_dispatch.cpp. With the layouts in Rust,
   most remaining C++ bridges for these families can move: Rust reads the
   payload directly (`ArrayHandle::from_value`, `table_handle` for hashes)
   instead of asking C++. Array's bridges have moved this way, apart from
   the few that build `Block`s or format with C++ helpers.

   Once a family's bindings and bridges are in Rust, its C++ methods often
   lose their last caller (every builtin method is a Rust binding). Find candidates by grepping for `->name(`, `.name(`,
   and `::name(` outside the definition, delete them, and let the build
   report the ones still called through an implicit `this`.
   A C++ API that extensions use can also vanish without being deleted:
   executables link libnatalie.a statically, so once nothing in the runtime
   references a .cpp file's object, the linker drops it and a shared library
   that calls into it fails to load (`CompilerTest#test_shared_libraries_*`).
   Make such small handle classes header-only, calling the Rust functions
   directly, as `ThrowCatchException` does.

5. **Finish the runtime and its platform services.** Port the remaining
   object families and builtins, then remove their C++ adapters. Move thread
   and fiber machinery, IO and process integration, and FFI in compatible
   pieces. Preserve the FFI path the self-hosted compiler uses to call LLVM.
   Move beyond the current object-only `no_std` build when a port needs Rust
   library support, and wire its dependencies into the normal build.

6. **Retire the C++ build and extension paths.** Move startup, initializers,
   native registration, and the linker driver off C++. Exercise normal
   executables, relocatable objects, shared libraries, the REPL, cached
   builds, and self-hosting with the Rust runtime. The C++ extension API is
   being dropped rather than ported: `require 'extension.cpp'` and the inline
   C++ macros (`__inline__`, `__call__`, `__function__`, `__define_method__`,
   `__bind_method__`, `__bind_static_method__`, `__alloc_func__`,
   `__cxx_flags__`, `__internal_inline_code__`) go away, and native code uses
   `require 'extension.rs'` and `__rust_call__` (see "Rust extensions" below).
   Tests that exercised runtime internals through C++ are ported to Rust
   extensions or deleted. `__constant__`, `__c_include__`, and `__ld_flags__`
   stay: constants compile through a C sidecar, not C++. Once nothing outside
   `src` calls it, the extension-facing C++ (`StringObject::create`, the
   `append` overloads, and the like) can be deleted as its last internal
   callers move. The finish line is a core build and ordinary Ruby programs
   that require neither a C++ compiler nor a C++ runtime. C dependencies such
   as Prism and Onigmo are a separate decision.

### Future work (after the port)

**Reduce `unsafe`.** The port leaves about 5,500 `unsafe` blocks. Most of
the FFI ones go away with the C++: C-ABI exports that only C++ called, the
outcome slots, and the `native_exception` parameter. Most of what remains is
heap access: a `Value` is a tagged pointer into a conservatively scanned
heap, and Rust reads object fields at fixed offsets. To shrink that, give
each object family a typed handle that is checked once when created from a
`Value`, with safe field accessors (`ArrayHandle` already works this way).
Then make internal functions take handles instead of raw `Value` or
`*mut c_void`, and keep `unsafe` in the layout, GC, FFI, and coroutine
modules. Do this after the C++ is gone, so the handles don't wrap raw
pointers that are about to disappear.

Use the focused verification below for each port. At the larger milestones,
also run the normal and self-hosted suites in supported build modes. Use the
existing debug and sanitizer checks when moving code they exercise. Treat the
sequence as a dependency guide and adjust it when a port exposes a different
boundary.

## Ruby-visible surface

Don't add Ruby methods, constants, or instance variables that MRI doesn't
have, private ones included, to hold port logic. Helpers like
`__partial_read_prologue`, `__drain_read_buffer`, or a cached `@__fields`
show up in `private_instance_methods`, `instance_variables`, `respond_to?`
with `true`, and backtraces, and MRI has none of them. Follow the shape of
MRI's own Ruby-side code (for example `../ruby/io.rb`): a public method calls
one native function, and argument checks, buffering, and error selection
live in Rust. Use one of the two bridges below: a Rust method binding, or
`__rust_call__` from Ruby that has `require 'natalie/inline'`. The `ENV`,
`Process`, `Dir`, `File`, `IO`, and `IO::Buffer` ports follow this rule.
Older prelude helpers that predate the port (`__data_inspect_current` in
`src/data.rb`, `__set_inspect_current` in `src/set.rb`, `__struct_values` in
`src/struct.rb`) still need moving.

### Rust method bindings

`gen.rust_binding(rb_class, rb_method, rust_function, argc:, kwargs:,
pass_block:, ruby_method_type:, visibility:, aliases:)` in
`lib/natalie/compiler/binding_gen.rb` defines a Ruby method backed by an
`extern "C"` Rust function. The generator writes `build/generated/bindings.rs`
(compiled into the runtime crate as `crate::bindings`): a `Binding` per method
and a wrapper that calls `bindings_support::call_binding`, which pops the
declared keywords, rejects unknown ones, checks the arity, and calls

```
rust_function(env, self, args frame, *const Keyword, block, native_exception, payload)
```

`nat_rust_init_bindings` defines them all during startup, then applies the
`undefine_instance_method`/`undefine_singleton_method` entries. Visibility is
`:public` or `:private` (module functions default to private).

`Keyword` is `{ value, given }`, one per declared keyword in order,
because `false` and an absent keyword both need distinct representations.
With `kwargs: true`, the binding accepts any keywords and passes the whole
keyword Hash as the only entry, for methods that forward or parse open
options.
The keyword pointer is null when the binding declares none, and the block
is null unless `pass_block: true` and a block was given.

On the Rust side, write a body
`unsafe fn(env, receiver, MethodArgs, Keywords, block, native_exception) -> RubyResult<Value>`
and export it with `rust_method!(rust_function, body)` from
`src/rust_method.rs`. `MethodArgs::get` reads missing arguments as nil, and
`Keywords::get(index)` returns `None` for a keyword the caller didn't pass.
`IO#read`, `readpartial`, `read_nonblock` (with `exception:`), and `write` in
`src/io_object.rs` use it. Methods that set
frame-local globals (`$~`, `$_`) must hand the caller's frame to the shared
implementation with `crate::env::caller_environment(env)`; sending the Ruby
method from Rust would set them in the wrong frame (see `Symbol#start_with?`).

`Kernel#respond_to?`, `respond_to_missing?`, and `BasicObject#method_missing`
are Rust bindings. `value.cpp` detects the default implementations by
comparing a method's entry against the entries recorded by
`Rust::record_default_coercion_hooks` right after `nat_rust_init_bindings`.

Array methods that touch storage directly (`first`, `last`, `push`, `insert`,
`pop`, `shift`, `rotate`, `compact`, `clear`, ...) live in `array_object.rs`.
They take the storage pointer from an `ArrayHandle`, hold a `GcLock` around
each storage call, and convert indices with `nat_rust_array_index_to_i64` so
bignums that fit in 64 bits still work. Index errors format the index as
text, since `i64::MIN` isn't a fixnum.

Hash adapters reach the C++ `HashObject` fields through small bridges in
`hash_object.cpp` (`nat_rust_hash_iteration_handle`, `nat_rust_hash_table_handle`,
`nat_rust_hash_table_of`, `nat_rust_hash_defaults_of`). `HashTableHandle` is
the friend that exposes private fields to those bridges. `[]=`, `delete`, and
`key?` call `nat_rust_hash_table_put`/`nat_rust_hash_table_lookup` with a
table handle; methods that copy whole tables (`replace`, `compact`,
`Hash.[]`) still go through C++ `copy_entries`.

When a C++ helper still has internal callers but its binding moves, prefer
pointing the C++ helper at the new Rust export (as `ArrayObject::try_convert`
calls `nat_rust_array_try_convert`) over keeping two implementations.

Targeted testing for a binding conversion should include the matching
`test/ruby/runtime_*_test.rb` files (`bundle exec ruby -Itest
test/ruby/runtime_constants_test.rb`). They exercise native callbacks that
mutate arguments, throw, or run GC mid-call; spec files rarely do. For
example, `const_get` has to walk a private copy of the path because
`const_missing` can replace the caller's string.

Every Ruby method is a Rust binding. `Thread#initialize` and the thread body
run in Rust; C++ keeps three bridges until the collector moves:
`nat_rust_thread_attach_native` (thread-locals, native handles, stack bounds,
main fiber), `nat_rust_thread_prepare_context` (the register snapshot
stop-the-world fills), and `nat_rust_handle_thread_exception`. A thread's
root exit goes through `fiber_object::root_exit_exception`, as for fibers.

Blocks whose body is Rust (`Symbol#to_proc`, `Method#to_proc`,
`Proc#ruby2_keywords`, `attr_*` methods, ArithmeticSequence's Enumerator
block) use `block::closure_env` for their captured values,
`block::checked_block` with a `CheckedMethodFn` body, and
`block::closure_value` inside the body to read the captures back.

`Object#allocate`, `dup`, and `clone` pick a constructor and copier per
object type in `object::allocator_for` and `object::copier_for`. Only
Fiber and Thread still construct in C++ (`nat_rust_construct_fiber`,
`nat_rust_construct_thread`), because their `Data` holds C++ members.

To find C++ nothing calls any more, link an executable from
`build/libnatalie.a` with `-Wl,-dead_strip`, keep every `_nat_*` symbol
as a root (`-Wl,-exported_symbols_list`), and read the dead-stripped
section of `-Wl,-map`. The compiler's IR only declares `nat_*` functions,
so those roots are complete.

Core `src/*.rb` files call Rust only through `__rust_call__` (`rust_call!`
exports). `__constant__('NAME', 'int', 'MACRO')` takes its value from a C
sidecar instead of the C++ one: pass1 gives each constant a symbol and emits
a `NativeConstantInstruction`, and the backend writes one C file per program
with the file's `__c_include__` headers and, for each constant,
`<symbol>` (the value) and `<symbol>_defined` (whether MACRO is defined). It
compiles that with `cc -c` and the native build's include flags, caches the
object, and links or merges it like the other native objects. The generated
IR reads both symbols and sets the constant only when it's defined, so the
old `#ifdef` behavior holds. Nothing runs at build time, so cross-compiling
works.

Each file that uses `__constant__` declares its headers:
`__c_include__ '<syslog.h>'`, `__c_include__ '"zlib/zlib.h"'`, or with a
guard macro, `__c_include__ '<netpacket/packet.h>', 'AF_PACKET'`.

When an extension needs a libc record whose layout differs by platform
(`struct passwd`, `struct group`, `struct utsname`), a C shim in `src/`
copies the fields into a fixed-layout struct for Rust (`src/etc_support.c`
for Etc). Rust then builds the Ruby values.

All the `lib/*.rb` extensions are Rust extensions: `syslog`, `zlib`,
`yaml`, `linenoise`, `socket`, `openssl`, `ffi`, and `fiddle`.

The next phase is roadmap steps 3-5: moving object storage behind Rust-owned
data blocks. `StringObject`'s `TM::String` is the largest remaining one; its
`string()` accessor has about 160 callers across `src/`, `lib/` extensions,
and `tools/`.

Rust code that needs the collector's recursive lock (what native code takes
with `g_gc_recursive_mutex`) holds a `crate::gc::GcLock` for the scope, as
`Class#superclass` does while it walks the ancestor chain.

`rust_binding` also takes `module_function: true` for Kernel-style module
functions (private instance method plus public singleton method), as
`Kernel#sleep` and `Kernel#__dir__` use.

### Rust calls from native macros

Ruby code that has `require 'natalie/inline'` can call an exported Rust
function with `__rust_call__('nat_rust_name', arg, ...)` (see
`native-code.md`). Like the other native macros, it compiles away: no Ruby method is defined, so nothing shows up in
`methods`, `respond_to?`, or backtraces. Without the require, the name is an
ordinary (undefined) method call. The first argument must be a string literal,
and the rest are positional, with no splats, keywords, or blocks.

`RustCallInstruction` compiles the macro into
`nat_llvm_rust_call_checked(env, self, @nat_rust_name, args, argc, outcome)`,
a checked call whose Ruby exits propagate like any other. Like every
`nat_llvm_*` entry in `src/llvm_runtime.rs`, it rethrows a native C++
exception through `nat_rust_rethrow_native_exception`, because compiled code
has no slot for one; step 6 removes native exceptions. The IR declares each named function once per
module.

On the Rust side, write a body
`fn(env, receiver, CallArgs, native_exception) -> RubyResult<Value>` and
export it with `rust_call!(nat_rust_name, body)` from `src/rust_call.rs`.
`receiver` is `self` at the call site, and `CallArgs::get` reads missing
arguments as nil. `src/env.rb` is the first user (`nat_rust_env_get`,
`nat_rust_env_set`, `nat_rust_env_delete`, `nat_rust_env_name`,
`nat_rust_env_pairs` in `src/env_object.rs`).

Use `__rust_call__` when Ruby code still decides control flow, such as ENV's
Hash-like methods, and only needs a native operation. Use `gen.rust_binding`
when the whole method moves to Rust.

### Rust extensions

`require 'name.rs'` (or `require_relative`) compiles a Rust extension and
links it into the program. The extension exports `rust_call!` functions,
and the Ruby side calls them with `__rust_call__`; there's no init function.
See `test/support/rust_extension/greeter.rs` and `lib/syslog.rs`.

- The macro expander records the file in `required_rust_files` (required
  once per program).
- `LlvmBackend#rust_extension_objects` compiles each file with `rustc`
  (`no_std`, `panic=abort`, the runtime's opt level) against
  `build/libnatalie_runtime.rmeta` and caches the object under the build
  directory, keyed by source, flags, and the metadata's timestamp.
- The runtime build emits that metadata next to its object
  (`--crate-name=natalie_runtime --emit=obj=...,metadata=...`), so extension
  objects resolve against the runtime's own symbols at link time.
- Extensions use `natalie_runtime::ext` (`Value`, `RubyResult`, `CallArgs`,
  `send_with_arguments`, `format_start`, `integer_error`, ...) and
  `natalie_runtime::rust_call!`. Widen `ext` as extensions need more; keep
  everything else crate-private.
- Extension files start with `#![no_std]`.
- An extension keeps per-object native state in a native data object, like
  MRI's typed data, instead of in instance variables. Call
  `ext::native_data_class(env, klass, ne)` on the base class before it has
  subclasses (they inherit it), then `set_native_data(object, pointer,
  Some(cleanup))` in `initialize` and `native_data(object)` to read it back.
  The collector runs `cleanup` when the object is freed. Keep only native
  memory there, since the collector doesn't trace through the pointer:
  `lib/zlib.rs` keeps its output in a malloc'd buffer and copies it into a
  new String when Ruby asks for it. These objects can't be `dup`ed.

When an extension needs a library whose structs are awkward to mirror in
Rust, put flat wrappers in a C file next to it and `require 'name.c'`.
`LlvmBackend#c_extension_objects` compiles it with `cc -c` and the same
include flags as the `__constant__` sidecar, caches the object under
`build_dir/c_extensions`, and links it with the Rust objects.
A vendored C library can be required the same way:
`lib/linenoise.rb` requires `linenoise/linenoise.c`. `lib/linenoise.rs`
shows how to call Ruby from a C callback: keep the env for the call that
runs the library, store a callback's Ruby error instead of unwinding through
C frames, and return it once the library call returns.
`lib/socket.rs` takes fds and packed sockaddr Strings, with
`lib/socket_support.c` for the structs whose layout varies by platform and
for errno and flag values. Its calls return nil when they would block, and
`lib/socket.rb` waits with `IO#wait_readable` and retries, so blocked
threads show as sleeping and can be killed.
`lib/openssl.rs` keeps each OpenSSL handle in a native data object (BN,
Cipher, Digest, PKey, X509 Certificate/Name/Store, SSLContext, SSLSocket);
`lib/openssl_support.c` wraps the OpenSSL calls that are header macros.
`lib/ffi.rs` keeps dlopen handles, prepared libffi calls, and pointer
addresses in native data objects (`FFI::DynamicLibrary`, `FFI::Function`,
`FFI::Pointer`). `lib/ffi.rb` resolves types to integer codes and converts
arguments; `attach_function` defines a Ruby method that calls
`nat_rust_ffi_function_call`. The REPL's `FFI::Pointer.from_env`,
`.new_env`, and `.new_value` use runtime `rust_call!`s in `src/rust_call.rs`
because they touch C++ `Env`.
`lib/yaml_support.c` wraps libyaml's parser and emitter for `lib/yaml.rs`;
`lib/yaml.rb` maps Ruby values to YAML events and tokens back to values.

Executables, shared objects, REPL inputs, and `-c` object output all link
the program's Rust and C extensions. Two objects that both require the same
extension can't be linked into one program, since each carries its symbols.

`require 'name.c'` compiles a C file for glue a Rust extension needs; with a
build directory, `BuildCache#c_object` caches it and rebuilds when an
included header changes. C++ extensions and the inline C++ macros are gone:
the compiler rejects `require 'name.cpp'` and macros like `__inline__` with
an error pointing to Rust extensions.

Shared and object output export `nat_init_<name>(Env *, Value, uint64_t *)`
(generated in IR), which runs the file's top-level code in a frame of its own
and returns a status with the value or exception in the outcome slot. Native
loaders call it through `nat_llvm_call_library_initializer`. REPL inputs export `EVAL`. Ordinary
programs compile no C++; linking still goes through the C++ driver because
the runtime contains C++ objects.

Tests that need native code use Rust extensions in `test/support/`:
`dispatch_probe.rs` (returns a send's escaping exit as a value),
`library_loader.rs` (dlopens shared output), `fixture.rs`, and
`gc_probe.rs`.

## Build and layout

- `src/rust_runtime.rs` is the root of the `no_std` runtime crate that Rake
  compiles with `rustc` as part of the normal build. Declare new Rust modules
  there and include their source files in the Rust object's prerequisites in
  `Rakefile`.
- Group Rust builtins by the Ruby class or module that owns them, as in
  `src/array_object.rs` and `src/kernel_module.rs`. The shared bridge lives in
  `src/rust_runtime.cpp` and `include/natalie/rust_runtime.hpp`.
- Keep operations that require the Rust standard library or panic machinery
  out of the current object-only build. Verify both debug and optimized
  object generation when adding code that can introduce a library dependency.
  Debug builds keep core's precondition checks, which reference panic
  symbols the link cannot resolve. Common triggers are `wrapping_shl`,
  `slice::contains` and other memchr users, `+=` on
  integers, `for` loops over array literals, `CStr::from_ptr`,
  `CStr::to_bytes`, `slice::from_raw_parts`, signed division, and casting an
  enum with explicit discriminants to an integer. Use `rotate_left`,
  `wrapping_add`, `strlen` with raw pointers, unsigned division, `match`
  arms, and explicit `while` loops instead.

## Startup

`src/bootstrap.rs` (`nat_rust_build_top_env`) builds the runtime: Class,
BasicObject, and Object are wired by hand, then the core classes and
modules, their constants (`src/platform_constants.c` supplies values from
system headers; `build/generated/platform.c` the platform, release date, and
revision), the standard IO streams, the special globals and their hooks,
and finally the builtin methods (`nat_rust_init_bindings`). Nothing can send
a Ruby method until the bindings are installed, so startup code builds
strings from bytes rather than calling `String` methods. The main thread is
still created in C++ (`nat_rust_prepare_main_thread`), and
`nat_rust_start_main_thread` records the default coercion hooks, finishes the
main thread's setup, and installs the signal handlers. `nat_rust_main`
(`src/top_level.rs`) drives startup for executables.

## Values, calls, and exits

- `top_level_constant` reads Object's own constant table first and only
  falls back to the full constant query (autoload, `const_missing`) on a
  miss. The query itself calls `top_level_constant(c"Object")`, so going
  straight to it recurses until the stack overflows at startup.

Rust raises Ruby exceptions with `crate::errors::raise(env, c"ArgumentError",
&[Part::Text(b"..."), Part::Inspect(value)], ne)`; the class is a constant
path from Object (`c"Math::DomainError"` works), and `raise_name_error`
builds a NameError with its `name`. `Part` covers literal text, `inspect`,
`to_s`, a value's class name, MRI's "inspect nil/true/false (and symbols),
otherwise the class name" descriptions, and integers. Use it instead of
adding a C++ `env->raise` bridge. Most of the old error bridges are gone; the
ones left format with C++ helpers (`EncodingObject::encode_codepoint`)
or raise LocalJumpError, KeyError, or errno-based errors.

Rust makes native blocks with `block::native_block(receiver, body, data,
arity)`: `body` is an `extern "C"` Rust function that gets the block's self
and `data`, which live in locals 0 and 1 of the block's closure. `block::sized_enumerator` uses it for `enum_for` size
callbacks (String, Hash, Array, Integer iteration, Range#each, Kernel#loop),
so no C++ `size_fn` helpers are needed.

Warnings go through src/errors.rs too: `errors::warn` (Kernel#warn's
"warning: " output), `errors::verbose_warn` (only when `$VERBOSE`), and
`errors::deprecation_warn` (only when `Warning[:deprecated]`).

Encoding lookups by name are in src/encoding.rs: `find_encoding`
(Encoding.find), `special_encoding` ("external", "internal", "locale",
"filesystem"), and `encoding_named` (plain names, ignoring case; C++ calls it
as `nat_rust_encoding_named`). `kernel_module::default_inspect` is the
`#<Class:0x...>` fallback that interpolation and an uninitialized Regexp
use.

- Use the existing tagged machine-word representation over the C ABI.
  Pack and unpack C++ `Value` with `nat_llvm_pack` and `nat_llvm_unpack`.
  Use the transparent Rust `Value` for tagged Ruby words. A status payload can
  also carry an exit pointer or a native number, so decode it according to the
  operation and status. Pass `Env *`, `Block *`, and heap objects as opaque
  handles.
- Keep raw pointer operations in small ABI adapters and document the caller's
  responsibility for handle lifetimes and writable output storage. Reuse the
  Rust block wrapper to pass positional arguments as a slice. Rust owns the
  argument frame and restores its starting offset with `Drop`. Each fiber's
  argument stack uses Rust's tagged value buffer, including growth, bulk
  copying, and tracing. C++ only supplies the active fiber's stack
  (`nat_rust_current_arg_stack`); Rust pushes and pops frames, reads a C++
  `Args` through its leading `ArgsCursor`, builds block argument arrays,
  and formats arity and keyword errors (`nat_rust_check_argc`,
  `nat_rust_check_keyword_args`, `nat_rust_keyword_rest`). args.cpp keeps
  only the C++ `Args` API that native code calls. LLVM sends, yields, and `super` use
  the same frame for fixed, splatted, and forwarded arguments. Forwarding
  reads from stack offsets so copying stays valid when appending grows the
  buffer.
  Rust advances the live argument cursor for positional and keyword removal.
  Rust also validates optional lookup against the live range and stack length.
  The original range remains available for implicit `super`.
  Rust can stand in for a borrowed C++ `Args` with `args::NativeArgs`
  (`borrowed(start, len, has_keywords)` or `empty()`), a `#[repr(C)]` mirror
  that args.cpp checks the size of; pass its address wherever an `Args *` is
  expected. It never owns its frame, so nothing pops on drop.
  A C++ `Args` window doesn't always end at the top of the argument stack:
  removing a trailing keyword shrinks the window but leaves the value on the
  stack. `Args::borrow_stack_frame` asserts the window is on top, so to pass
  a C++ `Args` to a Rust send, push its values into a fresh frame instead of
  forwarding its start and length.
- Rust decides how block arguments are unpacked, truncated, and padded.
  It converts destructured arguments with `to_ary`. The bridge supplies
  stack values and applies the final resize to the private argument array.
- The Ruby compiler emits the block `redo` destination after parameter
  binding. Rust recognizes the checked jump after protected regions run
  their handlers. The bridge supplies the invocation environment and fiber
  and calls the checked or native body.
- Block cells hold their captured environment, calling environment, and
  receiver in Rust. Rust traces the three references and reads the receiver
  before each invocation attempt.
- Method dispatch handles targeted returns and writes unhandled Ruby exits
  to the checked caller's exit slot in Rust. Native bindings, LLVM methods,
  and block-backed methods share the Rust positional range check. The bridge
  collects required keyword names for LLVM and block-backed methods when
  preparing an arity error.
- Rust validates required and unknown keywords and enforces `**nil`. The
  bridge reads the existing Ruby hash and formats the ordered diagnostics.
- Rust builds keyword rest in source order. The bridge reads hash entries
  and inserts the selected entries into a new Ruby hash.
- Rust walks method lookup chains and handles the `super` anchor and
  `undef_method` entries. Rust also owns the versioned per-module lookup
  cache and traces its method cells. Lookups read each table directly in
  Rust, including cache hits. The bridge supplies the lookup lock, ancestor
  links, and the current runtime-wide cache version.
- Rust resolves aliases to their original body. As in MRI, `super` from a
  copied method continues after its installed definition, using the original
  method's name. It falls back to the original definition when the installed
  one is not among the receiver's ancestors.
- Rust checks method visibility and walks ancestor membership for protected
  calls. A missing send carries its denial reason into the handler. Rust
  scopes that reason to the active fiber until the handler returns or exits.
- Native value and object sends use the same Rust resolver and checked
  dispatch. Immediate receivers follow the same visibility rules. The bridge
  supplies locked lookup, argument normalization, and method invocation.
- Rust prepends the missing method name to a traced argument frame for
  both ordinary dispatch and bound methods. The bridge copies the current
  argument window by stack offset, preserving the keyword hash and block.
  Dynamic sends use the same offset-based copy after consuming the name.
- Module comparisons, `Module#include?`, and `Module#ancestors` use the Rust
  ancestor walk. The bridge reads chain nodes and fills Ruby arrays.
- Rust resolves the Ruby class and existing singleton class for a tagged
  value. `is_a?`, `kind_of?`, and module case equality start their ancestry
  walk from the singleton class when present. The bridge supplies builtin
  classes and locks the ancestor walk.
- Rust classifies tagged values for native type predicates, frozen state, and
  instance-variable eligibility. Heap bignums report the Ruby Integer type.
- `Class#superclass` skips internal include and prepend nodes in Rust.
  Class declarations use the same checked lookup when validating a reopening.
- Rust initializes and copies the class metadata and traces its attached
  object. Native accessors share the metadata layout and class allocator
  callbacks use the native function signature.
- Rust validates superclass candidates for new classes and runs the shared
  class and module initializer block with a receiver scoped to that
  invocation. Rust builds the subclass's singleton-class chain and selects
  the inherited instance type. The bridge allocates cells, formats names
  and diagnostics, and stores the resulting links in the native layout.
- Rust resolves singleton classes for the Ruby method and compiled
  singleton-class operations. It reuses an existing class or builds a new
  one from the appropriate superclass. The native bridge prepares the name,
  attaches the class, and preserves freezing and chilled-string warnings.
- Block forms of `module_eval` and `module_exec` use the Rust invocation
  receiver and keep the block's captured lexical scope. Rust stacks method
  definition defaults on the current fiber for the duration of the call.
  The compiler adds the receiver's lexical scope to the invocation when it
  lowers a literal string for `module_eval` or `class_eval`.
- `instance_eval` and `instance_exec` use the Rust invocation receiver.
  Rust keeps the captured receiver on the active fiber for the existing
  method definition and class-variable lookup rules.
- Rust chooses the method-definition target. Compiled definitions return
  checked outcomes to LLVM, and the native bridge installs the method body.
- Rust applies initializer visibility and installs `module_function` copies
  for native, block-backed, and copied method bodies. The bridge allocates
  and copies method cells and serializes method table updates.
- Rust selects the body for `Module#define_method` and checks the owner of a
  copied method against the receiving class. The bridge coerces names and
  allocates the chosen method cell.
- The four `Module#attr` bindings share Rust's attribute definition loop.
  Rust handles the legacy boolean form and installs each reader before its
  writer. The bridge validates names and captures the interned ivar name.
  Generated readers and writers use the checked Rust ivar path shared with
  reflective access.
- Compiled instance-variable reads, writes, and `defined?` checks use the
  Rust ivar path. The LLVM bridge interns names and adapts the predicate to
  the compiler's existing `defined?` probe protocol.
- Rust dispatches instance-variable table operations for compiled,
  reflective, and native callers, including name enumeration and missing
  removal. The bridge holds the GC lock and checks names and mutability.
- The common object payload holds the class link, type tag, singleton class,
  frozen flag, and ivar table. Rust initializes, copies, moves, and traces
  the payload and releases its table on destruction. Native accessors read
  the shared layout directly. Rust propagates freezing along singleton links.
- `Kernel#define_singleton_method` shares Rust's body classification and
  owner validation. A copied method runs with the new singleton receiver.
- Rust selects the owner and installs method aliases with the original
  method's visibility. Both the `alias` keyword and `Module#alias_method`
  report failures through checked outcomes.
- Rust handles the method-table updates for `remove_method` and
  `undef_method`. The bridge locks lookup and mutation and invalidates cached
  results. Compiled `undef` uses the same checked validation as `undef_method`.
- Rust applies instance and class method visibility changes, including
  argument coercion and defaults for later definitions. The bridge locks
  named updates and invalidates cached lookups.
- Rust runs both passes of named `module_function` through checked outcomes.
  Instance visibility changes happen before singleton copies are installed.
- Rust validates the full argument list for `include` and `prepend` before
  dispatching feature and notification hooks through checked Ruby calls.
  Rust selects insertion points and propagates changes to existing includers.
  Module cells embed Rust-owned next and origin links and a traced includer
  list. Rust also owns and traces each proxy's wrapped module and includer.
  The native bridge allocates proxy cells under the GC lock.
- `Module#included_modules` uses the Rust ancestor walk and reports each
  module occurrence in lookup order, including includes and prepends.
- Reflective class-variable operations use checked Rust outcomes. Rust
  distinguishes local removal from inherited lookup, updates the variable's
  owner, and includes attached-class variables in singleton reflection.
- Compiled class-variable reads and writes use checked Rust outcomes and
  select their owner from the captured lexical scope. Only `||=` treats an
  undefined variable as nil before deciding whether to assign.
- Rust removes local constants and applies constant visibility and deprecation
  flags through checked outcomes. Removal unlinks the entry before issuing a
  deprecation warning and returns nil for an untriggered autoload.
- Rust selects the owner of a compiled constant assignment and installs values
  for compiled, reflective, and bootstrap writes. It preserves the previous
  entry's flags and controls first-assignment naming of class and module values.
  Constants record the file and line that assigned them, and reassigning one
  from Ruby code warns with both locations as MRI does.
- Module cells hold their local name bytes and namespace owner in Rust. Rust
  traces the owner and walks the namespace chain for qualified names. The
  bridge formats anonymous components and builds the resulting string.
- `const_get` and `const_defined?` share the Rust constant-path walk. The
  predicate checks the final entry without loading it or calling `const_missing`.
- Rust registers compiled autoloads without replacing initialized constants.
  `autoload?` walks pending registrations with optional inheritance and
  returns their frozen paths without running loaders.
- Method listings walk the same chain in Rust and select names by their
  effective visibility. Rust owns the symbol-keyed method tables, copies
  their entries, and traces their method cells. Included modules share the
  owning module's table. Listings track visited symbols in Rust and use
  the normal method lookup for effective visibility.
- `Module#constants` walks the receiver and inherited constant tables in
  Rust. `Module.nesting` walks the caller's lexical chain and uses the same
  module appender as `Module#ancestors`.
- Lexical scope cells hold an inline Rust payload for the parent scope
  and module. Rust initializes, copies, drops, and traces the links and reads
  them directly during constant lookup and nesting.
- Method cells hold their owner, lexical scope, captured environment, bound
  receiver, and alias link in Rust. The native invocation bridge reads the
  captured environment, lexical scope, and bound receiver together.
- Rust initializes and traces the shared Env reference layout, copies the
  links used by closures, and follows callers to find the active exception.
  Native accessors read and write the shared fields directly.
- Rust follows lexical environments to resolve the current method and yield
  target. It follows block callers to find the frame that owns regexp match
  state and propagates that state to the appropriate caller.
- Captured locals share a GC cell backed by Rust value storage. Rust reads,
  grows, writes, and traces the buffer, and the bridge allocates the cell
  under the existing GC lock.
- Catch-tag lookup searches the caller and outer environments in Rust.
  The native catch frame links to its caller so the active exception is
  visible to Ruby code inside the catch block.
- The checked bindings for `Kernel#catch` and `Kernel#throw` pass Rust
  outcomes directly to compiled callers. The bridge allocates the throw
  cell or constructs the uncaught-throw error, which Rust prepares and
  returns as a Ruby exception.
- The checked `Kernel#loop` and `Kernel#tap` bindings propagate block exits
  directly. Rust requests the enumerator for a blockless loop and reads
  `StopIteration#result` through checked dispatch.
- The throw cell holds a Rust payload for the tag and optional value.
  Rust reads and traces both through the native cell bridge.
- Exception cells use a shared payload initialized, copied, and traced in
  Rust. It holds the message, backtrace links, cause, and jump metadata.
  Rust reads it directly when checked exits match a jump target.
- Rust captures the first backtrace for a raised exception and inherits a
  cause from the active caller chain when applicable. Protected regions use
  a Rust scope guard to restore the previous `$!` on exit. Native code
  still publishes the raised exception to the thread's GC roots.
- Rust walks rescue patterns in order, preserves the explicit
  `LocalJumpError` rule for internal jumps, and sends `===` through checked
  dispatch. LLVM propagates exits from a matcher through the enclosing regions.
- Rust caches exception backtrace strings and locations separately and
  validates overrides from `Exception#set_backtrace`. The bridge constructs
  the Ruby arrays and raises the existing type error for invalid overrides.
- `Exception#to_s`, `message`, `inspect`, `detailed_message`, `==`,
  `initialize`, and `exception` return checked outcomes from Rust.
  `Exception.exception` uses the checked `Class#new` path. Equality requires the same class and
  compares the raw message and backtrace. The bridge supplies the class name
  and pops the `highlight:` keyword.
- Rust selects the exception for `Kernel#raise` and `Thread#raise`, including
  re-raising the active exception and applying cause and backtrace arguments.
  The bridge reads the native argument frame, calls Ruby conversion and
  initialization, and prepares thread-local GC state. The checked native
  binding for `Kernel#raise` delivers the exception as a Rust outcome.
  Bindings declared with `return_type: :checked` receive the full native
  argument frame, return a status, and write the payload to the caller's slot.
- Backtrace cells hold a Rust frame buffer with owned file and label bytes.
  Rust walks the frames for strings and locations, and the bridge creates
  the Ruby objects for each frame.
- During backtrace capture, Rust follows caller links for frames and
  lexical links for nested block labels. The bridge supplies source
  locations and formats method and module names.
- `caller` and `caller_locations` select a frame window in Rust before
  creating Ruby strings or locations. The bridge performs Ruby argument
  coercion.
- Backtrace location cells store and trace their path, label, and line in
  Rust. The bridge creates the Ruby strings directly from the frame bytes.
- Rust resolves lexical, qualified, and top-level scopes, probes constant
  tables, and chooses whether to reject a private name, warn, or call
  `const_missing`. The bridge formats diagnostics and invokes Ruby hooks.
  Rust unlinks the selected autoload registration under the constant-table
  lock before running its callback. On a checked exit it restores the original
  entry when the callback left a provisional value and preserves a replacement
  registration.
- Compiled constant reads return checked autoload and `const_missing`
  exits to LLVM so protected regions can run their handlers. Compiled
  and reflected reads share Rust's autoload decision and subsequent probe.
- Rust decides whether a class or module declaration creates or reopens a
  type. Compiled class declarations distinguish an omitted superclass from an
  explicit superclass so Rust can validate the latter on reopening. The
  bridge allocates and registers new types. LLVM runs the body after a
  successful definition.
- Constant entries place their Rust payload inline in a C++ GC cell. Rust
  initializes and drops the payload and traces its name, value, or autoload
  references through the collector's visitor. Rust stores and selects both
  block and native autoload loaders. The bridge allocates cells and invokes
  the selected loader through its native ABI.
- Rust owns the symbol intern table, which keys names by bytes and encoding
  and enumerates symbols for Ruby and the collector. Rust classifies names
  when inserting a symbol. The native bridge allocates symbol cells and
  serializes interning with the GC lock.
- Rust compares Symbol names by byte and formats bare and quoted names.
  `Symbol#name` caches the frozen String on its original symbol under the
  GC lock, preserving the symbol's encoding. The bridge allocates and
  traces the String.
- Rust invokes the checked body of `Symbol#to_proc`. It splits the
  receiver from the argument frame and forwards the remaining arguments,
  keywords, and caller block through public dispatch. The bridge allocates
  the closure and retains the captured method name.
- Symbol matching uses the frozen name and the shared Rust regexp
  operations. `match` and `match?` share String pattern coercion, and
  `match` dispatches from the Ruby caller so match globals are visible
  inside the block.
- Rust owns the symbol-keyed global variable table and handles lookup,
  assignment, aliasing, listing, and tracing. Aliases share a Rust payload
  inside a GC cell. Rust stores its value and read-only state, selects
  access hooks, and traces the payload. Rust implements the special-global
  read and write hooks. The native bridge supplies operations such as
  match string extraction, integer coercion, and error reporting.
- Rust owns the required-file table and updates `$LOADED_FEATURES`.
  The native bridge holds the GC lock across the initial lookup and
  registration. On a failed require, Rust removes the table entry and
  compacts the loaded-features array in place. Rust handles file-level
  returns and propagates other checked exits after rollback. The native
  bridge constructs the file's environment and argument frame and invokes
  the compiled body.
- Rust owns the caches for regexp literals and once-only interpolation.
  It tracks recursive ownership by native thread, commits completed values,
  clears failed evaluations, and exposes cached values to the collector.
  The native bridge handles interruptible waits and regexp construction.
- Rust reads and fills the cache slots for frozen string literals and traces
  registered string slots, including arrays registered by native units.
  The native bridge allocates strings and applies their chilled or frozen state.
- The generated interpolation append delegates conversion outcomes and
  encoding-aware appends to Rust. Interpolated regexp compilation can use
  the assembled string's encoding as its pattern encoding.
- Rust drives byte, character, codepoint, and grapheme iteration. It keeps
  a byte offset across block calls and reads each element from the current
  string. The native bridge supplies encoding-specific decoding, sizes
  enumerators, and allocates character and grapheme strings.
- Rust drives the first-character operations `String#chr` and `String#ord`
  and writes reversed strings in character order. `String#reverse!` fills
  the replacement buffer directly before installing it on the receiver.
- Rust validates case conversion options and assembles the result for
  `capitalize`, `upcase`, `downcase`, `swapcase`, and their bang variants.
  It calls Onigmo's encoding-specific case tables directly through
  src/onigmo.rs, which mirrors `OnigEncodingType` and maps Natalie encoding
  numbers to Onigmo encodings (`onig_encoding`, `nat_rust_onig_encoding`).
- Rust compares String bytes and resolves encoding ties. Reverse comparison
  callbacks share the fiber's recursion guard. String and Symbol case
  comparisons share the ASCII traversal and full case folding.
- Rust renders `String#inspect` and `String#dump` with shared escape
  formatting. It keeps original bytes for malformed characters and adds
  the encoding suffix for dumps of ASCII-incompatible strings.
- Rust parses escape sequences and encoding suffixes for `String#undump`.
  It validates Unicode scalars and shares UTF-8 emission with regexp
  preprocessing, then resolves the encoding name and tags the result.
- Rust advances encoded characters and carries across them for
  `String#succ`, `String#succ!`, and the shared String and Symbol range
  iterator, using Onigmo character boundaries and classification from
  src/onigmo.rs.
- `String#upto` and String and Symbol ranges share a Rust traversal for
  bounded and endless iteration. Rust advances decimal strings directly
  with their original padding and yields through checked outcomes.
- Rust dispatches Range traversal and advances immediate integers directly.
  Native operations supply big integer arithmetic and Ruby method sends.
  `Range#each`, `#to_a`, `#first`, and `#include?` consume the iterator
  in Rust. Integer membership compares endpoints at their full precision.
- `Range#last(n)` jumps to the requested tail when both bounds are
  integers. Rust validates the bounds for `Range#bsearch` and selects the
  integer or floating-point search.
- Rust selects the iteration path for `Range#step` and `Range#%` and
  counts the stride for successor-based ranges. Numeric ranges use
  `Enumerator::ArithmeticSequence`.
- Rust drives `Enumerator::ArithmeticSequence` for direct block iteration
  and for the Enumerator yielder. Rust computes the exact integer and
  rounded floating-point counts and selects the reported size. The bridge
  supplies Ruby arithmetic and retains the traced count cache.
- `ArithmeticSequence#last` starts at the requested tail using the shared
  count. Integer tails use the same indexes as iteration, while float
  tails use the last value as the rounding anchor.
- ArithmeticSequence equality compares the endpoints, stride, and
  exclusivity in Rust. Hashing uses the same fields and the shared ordered
  hash accumulator.
- Rust formats Range and ArithmeticSequence values with a shared range
  renderer. The formatter uses the fiber's inspection recursion slot
  while it calls Ruby methods on the endpoints.
- Range endpoints and initialization state live in Rust-managed inline
  storage. Rust validates, copies and traces the bounds and compares
  recursive ranges using the fiber's comparison slot.
- Rust parses and intersects character selectors for `String#count`,
  `String#delete`, and `String#squeeze`. It keeps multibyte ranges as
  intervals and compacts output while traversing encoded characters.
- `String#tr` and `String#tr_s` share the selector parser and retain
  range order to map source characters to replacements. Rust handles
  complements, repeated mappings, padding, and squeezing translated runs.
- Rust drives scrub's encoded chunk traversal and replacement blocks with
  checked outcomes. It validates replacement strings and detects a resized
  or reallocated receiver after a callback. The native bang method installs
  the finished buffer after checking frozen state.
- Rust drives the match loop for `String#scan`, advances empty matches from
  their actual byte offset, and publishes the last match on normal completion.
  The native bridge supplies regexp search and capture values.
- Rust resolves literal byte matches and builds the three result strings for
  `String#partition` and `String#rpartition`. Regexp separators use the same
  checked search as scan, which supplies match offsets and updates `$~`.
- `String#byteindex` and `String#byterindex` share the literal search and the
  checked regexp search. Rust resolves offsets, checks their character
  boundaries, and reads the current bytes after needle coercion.
- `String#index` and `String#rindex` use the same search, converting between
  character positions and byte offsets in Rust. `String#include?` shares
  the boundary-aware literal search.
- Rust splits `String#lines` and `String#each_line` from a snapshot of
  the receiver. It handles encoded delimiters and paragraph runs, and
  reads the current literal separator after each yield.
- Rust checks literal prefixes and suffixes for `String#start_with?` and
  `String#end_with?`. Regexp prefixes use an anchored Onigmo match with
  the original pattern and publish the caller's match state.
- Rust drives `String#split` for whitespace, characters, literal separators,
  and regexps. It owns the search region across yields and checks the receiver
  and literal separator before using further offsets after a callback.
- Rust drives `String.try_convert` through `respond_to?` and `to_str`.
  String and Symbol share pattern coercion and dispatch for `match` and
  `=~`. They yield the result of `Regexp#match` through checked outcomes
  after updating the caller's match state. Their `match?` methods use the
  shared regexp predicate.
- Rust drives `String#sub`, `String#gsub`, and their mutating variants.
  It shares regexp search, assembles output using compatible encodings,
  and checks the receiver after a replacement callback before reusing
  offsets. Replacement templates use the shared MatchData capture lookups.
- `String#[]`, `String#slice!`, and `Symbol#[]` share Rust character,
  literal, and regexp slicing. Rust normalizes ranges, copies spans at
  character boundaries, and resolves regexp captures after publishing the
  match. In-place slicing checks the live receiver after coercion, copies
  the removed bytes, and shifts the remaining bytes before truncation.
- `String#[]=` resolves character ranges and regexp captures in Rust and
  shares encoding-aware byte splicing with `String#bytesplice`. It checks
  the live receiver after replacement coercion before committing the edit.
- Rust validates String initialization options, copies replacement bytes,
  and controls when the receiver is updated. The bridge provides keyword
  access, encoding lookup, and allocation of the backing buffer.
- Rust decides whether unary String operators return the receiver or a
  copy. It also drives binary copies, encoding changes, ASCII byte checks,
  and the encoding validity cache. The encoding objects still validate
  individual encodings.
- Rust scans integer text for `String#to_i`, `#hex`, `#oct`, and the
  String path of `Kernel.Integer`. Small results use tagged integers and
  large results use the native bignum backend. `String#sum` accumulates
  unsigned bytes and applies the requested checksum width in Rust.
- Rust scans floating-point text for `String#to_f` and the String path of
  `Kernel.Float`. The native bridge rounds the normalized text with
  `strtod` before allocating the Float.
- `String#to_r` and the String conversion in `Kernel.Rational` share the
  Rust decimal scanner. Rust reads the coefficients and computes the decimal
  scale. The native Integer and Rational backends apply the scale and reduce
  the result.
- Rust formats `Float#to_s`, `Float#inspect`, and the Float payload in
  `Marshal.dump`. The C `dtoa_r` routine writes the shortest decimal digits
  into a caller-owned buffer, and Rust adds the decimal point, sign, and
  exponent for each format.
- Rust carries out Float's four basic arithmetic operations and uses both
  replacement operands after Ruby coercion. The checked bindings preserve
  Ruby exits through coercion and operator sends. Range bsearch shares the
  Float allocation bridge.
- Heap Integers (bignums, anything outside -2^62..2^62-1) are Rust objects:
  an object header followed by the vendored library's `bigint` struct
  (src/bigint.c, include/natalie/bigint.h). src/bignum.rs allocates them
  (`nat_rust_box_bigint`), frees them, and is "the native bignum backend"
  below: `Owned`/`Operand` wrap `bigint_*` for arithmetic, truncated
  divmod, comparison, bit queries, parsing, and Float conversion, and
  `into_value` returns a fixnum when the result fits. C++ `BigInt` is a
  value wrapper over the same struct, and C++ `Integer` only keeps the
  accessors C++ callers still use.
- Float comparisons share the checked coercion and operator-send paths.
  Rust compares Float and fixnum operands directly, and the native bignum
  backend compares the exact integral part of a Float against a bignum.
- Rust handles Float predicates, unary operators, adjacent-value stepping,
  and integer conversion. Finite values in fixnum range truncate directly
  to tagged Integers. The native bignum backend converts larger values
  without narrowing them to a machine integer first.
- Float rational conversion decodes and reduces the exact binary fraction
  in Rust. `numerator` and `denominator` build only the requested component.
  Large Float-to-Integer conversions reuse the same binary decomposition.
  The native bridge boxes large shifted integers and constructs the reduced
  Rational. `Kernel.Rational` converts Float operands before exact division.
- Float modulo and `divmod` share the remainder and sign adjustment in
  Rust. `divmod` derives the integer quotient from the unadjusted
  remainder, avoiding a premature rounding in floating-point division.
- Float exponentiation uses the replacement operands from checked
  coercion. Rust reduces the phase for negative bases with fractional
  exponents and builds the principal complex result. `Float#coerce` shares
  numeric conversion and two-element Array construction with other methods.
- Float rounding, floor, ceiling, and truncation use Rust to select
  precision and rounding behavior. Negative precision and high positive
  precision use the native Integer backend for exact decimal arithmetic.
  `Float#round` accepts the same `half:` options as Integer rounding.
- `Integer#times`, `#upto`, and `#downto` share a checked Rust loop and
  lazy Enumerator sizing. Rust advances fixnums directly and uses the
  native Integer backend at bignum boundaries. Generic endpoints still
  use Ruby comparison.
- Rust implements Integer bitwise operations, signed shift direction, and
  fixnum bit lengths. The native bignum backend supplies wide bitwise
  arithmetic and magnitude metadata for `bit_length` and `size`. Integer
  and Float share the checked numeric coercion bridge.
- Integer addition, subtraction, and multiplication use widened Rust
  arithmetic for fixnums and dispatch to the native bignum backend for
  wider results. Mixed Float operations and coerced operands use checked
  Rust dispatch. Successor and predecessor reuse the Integer iteration step.
- Integer equality and ordering share exact mixed-numeric comparison with
  Float. For other operands, equality reverses the call and ordering
  dispatches on both values returned by `coerce`.
- Integer division, modulo, and `divmod` use the same floor adjustment.
  The native bignum backend provides the truncated quotient and remainder
  in one pass. Integer `divmod` shares Float's quotient recovery for a
  Float divisor and calls `coerce` once for the pair.
- Integer `fdiv` and `Rational#to_f` round scaled Integer quotients from
  their exact remainder. This handles operands outside the Float range and
  rounds subnormal results in steps of the smallest positive Float.
- Integer exponentiation uses Rust exponentiation by squaring and shares
  Float's mixed-power path. Modular powers reduce after every
  multiplication and read bignum exponent bits from the native backend.
  Exact reciprocals use the existing power size limit and a normalized
  Rational result.
- Integer decimal rounding and Float's exact rounding path share Rust
  quotient adjustment for directed and halfway modes. A bit-length check
  avoids building a decimal scale when Integer rounding can return zero.
  The bridge converts the scaled decimal coefficient to Float for positive
  Float precision.
- Rational rounding uses the same exact quotient adjustment. Positive
  precision returns a reduced Rational, and a terminating fraction can
  return directly once the precision covers all its decimal places.
  Rust also normalizes numerator and denominator signs and reduces
  fractions before calling the native Rational allocator.
- Rational arithmetic computes exact Integer products and powers in
  Rust. Mixed Float arguments reuse the Float arithmetic and power
  implementations. Unsupported operand types use the checked numeric
  coercion bridge, which also preserves exits from Ruby callbacks.
- Rational comparison uses exact cross-products for Integer and Rational
  operands and follows Ruby's Float conversion rule for Float operands.
  Rational coercion converts a Complex operand to a Rational pair only
  when the imaginary part is an exact zero. An already Rational real
  component is reused so the fraction retains an Integer numerator.
- Rational accessors and Marshal's dump pair read the same tagged
  components used by arithmetic. Formatting uses Rust's Integer renderer
  and writes one US-ASCII String. Integer iteration uses exact Rational
  floor and ceiling for its bounds.
- A Rational cell holds an inline Rust payload for the immutable
  numerator and denominator. Rust initializes, copies, and traces both
  values, and rounding reads them directly from the receiver.
- Complex cells use inline Rust storage for their real and imaginary
  components. Rust initializes, copies, and traces the fields, and both
  the checked accessors and Rational coercion read the same payload.
- `Kernel.Complex` normalizes both arguments in Rust, validates `to_c`
  results, and uses checked dispatch for Numeric callbacks. It shares
  Rust's Complex text parser with `String#to_c`. The strict path checks
  the whole string, and the prefix path retains the last complete
  expression. Both use the existing Integer, Float, and Rational
  conversion machinery for components.
- `Kernel.Rational` converts strings, Floats, Integers, and custom
  conversion methods in Rust. Two exact operands use the same quotient
  helper as `Rational#/`. Other Numeric operands can supply their own
  division.
- Decimal fraction parsing and numeric rounding share Rust's power of
  ten helper. Parsing validates the denominator before scaling and
  reduces a zero coefficient without allocating a decimal power.
- `Kernel.Float` and `Float#coerce` share Rust's numeric conversion.
  Builtin Integers and Rationals use exact Float rounding, and other
  arguments use checked `to_f` dispatch. String conversion shares
  `String#to_f`'s scanner with strict syntax and null-byte checking.
- `Kernel.Integer` uses the same Rust digit scanner as `String#to_i`.
  Negative radices have a fallback base for unprefixed input. Rust
  handles Float truncation and checked `to_int` and `to_i` callbacks.
- `Kernel.Array`, `Kernel.Hash`, and `Kernel.String` select and validate
  conversion methods in Rust. Their optional dispatch honors private
  converters, `respond_to?`, and custom `method_missing`, and carries its
  Ruby exits through the checked call path.
- Native `Value` coercion for Array, Float, Hash, Integer, IO, and String
  uses the Rust conversion path. Existing C++ callers unwrap its outcome.
  Rust String methods, Regexp initialization, and Integer indexing use the
  same path directly.
- Compiled explicit splats use `to_a` in Rust. Multiple assignment and
  block autosplat use `to_ary` and copy the extracted elements for their
  private argument arrays. Splatted case comparisons snapshot the patterns
  before calling Ruby, and all three operations propagate checked outcomes.
- Integer string conversion and inspection render tagged values and bignum
  magnitudes in Rust. Power-of-two radices group bits directly. Other
  radices divide a scratch copy into multi-digit chunks, preserving zeros
  between chunks. String construction copies the finished US-ASCII bytes.
- Integer-to-Float conversion reads the bignum magnitude directly and rounds
  to binary64 using the discarded bits. Ruby methods, Rust mixed-numeric
  operations, and native bignum callers share the conversion.
- Integer bit indexing reads limbs with two's-complement sign extension.
  Slicing uses the Rust shift and mask paths, clips negative offsets before
  shifting, and checks beginless ranges without constructing a mask.
- Integer bit operations and mask predicates read signed words in Rust.
  Predicates stop as soon as a word determines the answer. The bit
  operations pass the resulting magnitude to the native Integer allocator.
- Ruby shifts use Rust magnitude shifts. Negative right shifts use discarded bits to round down, including
  when the rounding increment creates another word.
- Integer `gcd`, `lcm`, and `gcdlcm` share Euclid's algorithm in Rust,
  including the divisor used to normalize a Rational. Integer square root
  uses integer Newton iteration for fixnums and bignums.
- Integer character conversion and String's integer append select and
  validate codepoints in Rust. ASCII and binary use one byte, and UTF-8
  shares the Rust encoder used by native encoding callbacks. Other
  encoding objects supply their codepoint rules and bytes at the boundary.
- String character counts, regexp starting positions, and MatchData
  character spans share the Rust traversal of encoding boundaries. Rust
  decodes each character from the string's bytes and encoding number.
- Rust drives `Regexp#match`, `Regexp#match?`, the match operators, and
  shared byte-offset matching. It orders coercion and validation, publishes
  match state, and yields MatchData through the checked block path. Rust
  calls Onigmo, manages temporary engines and search regions, and transfers
  regions to MatchData after successful allocation.
- Regexp keeps its compiled Onigmo engine, frozen pattern snapshot, and
  options in inline Rust storage. Its state is installed after compilation
  succeeds. Rust traces the pattern and releases the compiled engine.
- Rust prepares and owns the temporary pattern buffer, selects compilation
  options and encoding, snapshots the source, calls `onig_new`, and installs
  the compiled state on success. Rust distinguishes
  ASCII escapes from high bytes in `/n` patterns, so the self-hosted compiler
  receives the expected source encoding.
- Rust parses Regexp constructor flags and rechecks the receiver after
  coercion. Both Ruby initialization and native copying preserve the source
  regexp's compiled encoding.
- Rust reports the compiled encoding and returns source copies with that
  encoding. The frozen pattern retains the preparation encoding for searches
  that need to compile a temporary engine.
- Rust walks the Onigmo name table and builds the ordered results for
  `Regexp#names` and `Regexp#named_captures`. MatchData uses the same
  traversal for inspection labels. Checked callbacks carry errors back
  out of Onigmo.
- Rust renders `Regexp#inspect`, `Regexp#to_s`, and `Regexp.quote`. It
  reads and writes encoded characters itself and checks scoped option groups
  with Onigmo when their boundary is ambiguous.
- No C++ calls Onigmo any more. src/regexp_object.cpp only keeps
  `regexp_new` and `regexp_encoding` for the C++ callers left (the LLVM
  runtime and `Encoding.compatible?`), and MatchData has no C++ file.
- Rust builds `Regexp.union` from the argument frame or a converted array.
  It shares `Regexp.try_convert`, preserves empty alternatives, and selects
  the result encoding before compiling the assembled pattern.
- Rust compares Regexp source bytes, options, and encodings for both Regexp
  and MatchData. Regexp hashing uses the source and matching flags.
- Rust reads Regexp options and resolves `Regexp.last_match` from the
  caller's match state with the shared MatchData capture lookup.
- Blocks share the match state of their lexical environment. Rust promotes
  the state into the first captured heap environment and traces it from
  escaping blocks. A fiber records its own matches when it calls a block
  captured by another fiber.
- Rust selects MatchData groups and builds capture arrays, including slices
  with unmatched groups. `values_at` shares capture lookup and range
  normalization with `[]` and pads ranges in the result array. The native
  bridge reads Onigmo capture spans and resolves names using the match region.
  Capture offset methods use the same lookup and return byte or character
  positions directly from the span.
  `match_length` counts the capture's characters without allocating a string.
  Rust also copies the prefix and suffix of the frozen match subject.
  `named_captures` and `deconstruct_keys` build their hashes in Rust using
  Onigmo's name order and lookup of the last participating capture.
  MatchData equality and hashing include every capture span, including
  unmatched groups, alongside the subject and regexp.
  Rust formats MatchData inspection in capture order. Onigmo supplies the
  label for each capture index, including duplicate names.
- MatchData keeps its subject, regexp, and owned Onigmo region in inline
  Rust storage. Rust traces the Ruby references and drops the region.
  A duplicate gets an independent region and shares the frozen subject.
- `src/file_object.rs` expands paths for `File.expand_path`: tilde and
  `~user` expansion, joining a relative path to its directory or the working
  directory, and lexical `.`/`..` resolution. A leading run of slashes is
  kept as MRI does. The bridge converts arguments with `to_path`, checks
  encoding compatibility, and looks up home directories.
- `src/signal_module.rs` holds the signal names and numbers for
  `Signal.list` and `Signal.signame`, with tables for macOS and for Linux on
  x86-64 and AArch64.
- `src/time_object.rs` normalizes `Time` construction arguments: UTC offset
  strings and military zone letters, timezone objects through
  `utc_to_local` and `local_to_utc`, month names and numbers, and bounded
  date and time fields. A timezone object's offset comes from the `to_i` of
  its `local_to_utc` result, or from the wall clock fields of its
  `utc_to_local` result, as in MRI. The C++ Time cell still owns `struct tm`
  and the C library time functions. A time with a fixed offset keeps the
  real instant and shows the wall clock at that offset; only `"UTC"`, `"Z"`,
  and `"-00:00"` make it a UTC time.
- `src/ioutil.rs` parses the options for opening a stream: the mode argument
  (an Integer, or a string such as `"r+b:UTF-8:EUC-JP"`) and the `mode:`,
  `flags:`, `encoding:`, `external_encoding:`, `internal_encoding:`,
  `textmode:`, `binmode:`, `autoclose:`, and `path:` keywords. It removes
  each keyword from the hash, raises for conflicts and leftover keywords, and
  fills a C-layout `OpenOptions`. The C++ `ioutil::flags_struct` only holds
  that result for `IO#initialize`, `File#initialize`, `IO.pipe`, and
  `IO.read`.
- `src/time_object.rs` implements every `Time` method. The integer
  seconds, optional Rational subsec (a zero word means none), `struct tm`
  fields, owned zone name, and mode (local, UTC, fixed offset) live in the
  C-layout `TimeState` inside `TimeObject`, which marks the values and
  frees the zone. Fields come from `localtime_r` (after `tzset`), `gmtime_r`,
  `mktime`, and `timegm`. Rational arithmetic goes through
  `kernel_rational` and Ruby operators, so bignum seconds and subsecs work.
  Class methods allocate from the receiver, so subclasses get subclass
  instances. `strftime` replaces `%z` with the time's own offset, since
  Darwin uses the process timezone. Native callers (`lib/date.cpp`) use
  `TimeObject::build_string`.
- `src/random_object.rs` implements every Random method and `Kernel#srand`.
  The seed and Mersenne Twister live in the C-layout `RandomState` inside
  `RandomObject`. Entropy for new seeds and `Random.urandom` comes from
  `arc4random_buf` on macOS and `getrandom` on Linux.
- `src/boolean_methods.rs` implements NilClass, TrueClass, and FalseClass.
  `nil.to_s`, `true.to_s`, and `false.to_s` each return one cached frozen
  string held in a Rust static; `gc.cpp` marks them through
  `nat_rust_boolean_string`.
- `src/fiber_object.rs` implements Fiber's attributes: `Fiber.[]`/`[]=`
  (looking up the resuming chain), `storage`/`storage=` and the storage
  check `Fiber.new` uses, `Fiber.blocking`/`blocking?`, the scheduler
  accessors, `alive?`, `status`, `hash`, and `inspect`. Storage, creation
  file and line, and the blocking flag live in the C-layout
  `FiberAttributes` inside `FiberObject`. `Fiber#initialize`, `#resume`,
  and `Fiber.yield` switch coroutines in Rust. `src/fiber_switch.c` compiles
  minicoro and wraps the calls that touch its structs (creating a coroutine,
  reading its user data) plus the ASan stack-switch hooks, which only the C
  compiler knows are enabled; Rust calls `mco_resume` and `mco_yield`
  directly. The fiber body runs in a detached `StackEnv`. A Ruby exception
  that ends it is re-raised by the resumer; a `return` can't leave the fiber
  and becomes `LocalJumpError: unexpected return`. Stack-end markers must be
  pointer-sized locals: the collector scans in aligned words. The collector
  still traces and destroys fibers in C++ (`visit_children`,
  `~FiberObject`).
- `src/thread_object.rs` implements Thread attributes and locals: `name`,
  `priority` (clamped to -3..3 and passed to `pthread_setschedparam`),
  `status`, `alive?`, `stop?`, `to_s`, the `abort_on_exception` and
  `report_on_exception` flags, thread variables, and fiber-local `[]`,
  `[]=`, `fetch`, `key?`, and `keys`. The name, variables hash, creation
  file and line, priority, and flags live in the C-layout `ThreadAttributes`
  inside `ThreadObject`. Status, sleeping, and lifecycle stay in C++, read
  through `nat_rust_thread_status`.
- `src/thread_object.rs` also owns interrupts and sleeping: `Thread#raise`,
  `#kill` (and `Thread.kill`/`exit`), `#wakeup`/`#run`,
  `#pending_interrupt?`, `Thread.pass`, `Thread.handle_interrupt`'s mask
  push and pop (through `__rust_call__` in `src/thread.rb`), checkpoint
  delivery, and `sleep` (Kernel#sleep and Mutex#sleep reach it through
  `ThreadObject::sleep`). The pending queue, mask stack, and delivering
  exception live in `ThreadInterrupts`, with malloc'd `ValueList`s that
  `ThreadObject` marks and frees. The interrupt lock, sleep lock, and sleep
  condition are pthread objects owned by `ThreadObject`; Rust takes them
  through pointers with RAII guards. Lock ordering: `raise` takes the two
  locks one after the other, and `sleep` holds the sleep lock while briefly
  taking the interrupt lock to deliver before waiting. A parked
  `ThreadKillError` preempts the queue; it's a `BasicObject` subclass, so
  `nat_rust_thread_is_kill_exception` checks its class natively. Native
  checkpoints call `ThreadObject::deliver_current_pending`.
- `Thread.current`, `main`, `stop`, the process-wide
  `abort_on_exception`/`report_on_exception` defaults (Rust statics, read
  by the native thread entry through `nat_rust_thread_global_abort_on_exception`
  and `nat_rust_thread_default_report_on_exception`), `Thread#join`, and
  `Thread#value` are in Rust. `ThreadObject::join_native` still waits on the
  `std::thread`, which C++ creates.
- `Thread::Mutex` is implemented in `src/thread_object.rs` over a pthread
  mutex owned by `MutexObject` (`MutexState` holds a pointer to it and the
  owning thread and fiber). Locking only uses `trylock`, polling every
  100µs while contended and delivering :on_blocking interrupts when the
  lock is interruptible. The thread counts as sleeping while it waits,
  including while `Mutex#sleep` reacquires the mutex: `Queue#push` spins on
  the waiter's status while holding the queue's mutex, so a waiter that
  read "run" there would deadlock. Owner bookkeeping (`record_owner`,
  `release`) stays in C++ under the GC lock, alongside the thread's mutex set.
- `File#initialize`, `File.absolute_path`, and `File.expand_path` bind
  straight to Rust in `src/file_object.rs`. `File.new` parses its options with
  `ioutil::parse_open_options` and opens a path with `open(2)`, or checks an
  Integer descriptor against the mode with `fdopen`. C++ callers (`tempfile.cpp`,
  `Kernel#__dir__`) reach the same code through `FileObject::initialize` and
  `FileObject::expand_path`.
- The `File` path syscalls (`access` checks, links, `rename`, `mkfifo`,
  `chmod`/`chown` and their descriptor forms, `umask`, `readlink`,
  `realpath`, `truncate`, `unlink`, `flock`, `utime`, `lutime`) are Ruby in
  `src/file.rb` over `__rust_call__` into `src/file_object.rs`
  (`nat_rust_file_chmod`, `nat_rust_file_flock`, and the rest). Rust converts
  path arguments with `dir_object::path_argument`, checks C int and uid/gid
  ranges, and raises `SystemCallError.exception(path, errno)` itself.
  `readable?`, `writable?`, and `executable?` check the effective ids with
  `faccessat(AT_EACCESS)`; the `_real?` forms check the real ids.
- `Dir` is Ruby in `src/dir.rb` over `__rust_call__` into `src/dir_object.rs`
  (`nat_rust_dir_open`, `read`, `seek`, `chdir`, `home`, and the rest), which
  wraps `opendir`/`readdir` and friends. Path arguments go through
  `path_argument` (`to_path`, then `to_str`), which `File` can share. The C++
  `DirObject` only stores the `DIR *`, path, and encoding for the collector
  and closes the handle in its destructor. `dirent.d_name` is at offset 21 on
  macOS and 19 on glibc.
- `File::Stat` keeps `struct stat` in the C++ `FileStatObject`, which only
  exposes raw fields to Rust through `nat_rust_stat_field`. Every method is
  Ruby in `src/file.rb`, reading fields with
  `__rust_call__('nat_rust_file_stat_field', index)`. `nat_rust_file_stat`,
  `lstat`, `object_stat` (paths or IO-like objects), and their `_quiet` forms
  fill a new `File::Stat` with `stat`, `lstat`, or `fstat` without knowing
  the struct layout. The quiet forms return nil on failure for the `File` and
  `FileTest` predicates.
- `Process` is Ruby in `src/process.rb` over `__rust_call__` into
  `src/process_module.rs` (`nat_rust_process_pid`, `set_user_ids`,
  `getrlimit`, `kill`, `wait`, `fork`, and the rest). Rust resolves user and
  group names for `uid=` and friends, and keeps the `maxgroups=` value, so no
  helper methods or module instance variables are visible. `wait` sets `$?`
  through the C++ `set_status_object`, since Ruby code can't assign `$?`.
  `Kernel#fork` and Kernel#` are Ruby too; backtick reads from `IO.popen`.
- `src/process_module.rs` also implements `Kernel#spawn` and `Process.spawn`.
  It builds argv and envp in malloc buffers and calls `posix_spawnp`, using
  `/bin/sh -c` when the command string has quotes, `$`, or redirection.
- `Symbol#succ`, the case methods, `casecmp`, `casecmp?`, `end_with?`, and
  `length` are Ruby in `src/symbol.rb` over `Symbol#to_s`. `start_with?` stays
  native because a Regexp prefix must set the caller's `$~`.
- `IO::Buffer` methods bind straight to Rust with `gen.rust_binding`, in
  `src/io_buffer_object.rs`. `src/io/buffer.rb` only defines MRI's constants
  and error classes, using `__rust_call__` for `PAGE_SIZE` and
  `HOST_ENDIAN`. The C++ `IoBufferObject` embeds an `IoBufferState` (base,
  size, flags, source) for the collector and calls Rust to release it.
  `get_value` and `set_value` go through `String#unpack1` and `Array#pack`.
  `for`, `string`, and `locked` release or unlock after their block even when
  it raises. Prelude class bodies run in alphabetical file order, so
  `src/io/buffer.rb` can't use methods defined in later files such as
  `numeric.rb` or `kernel.rb` at load time.
- `IoObject` keeps its fields in a C-layout `IoState` that
  `src/io_object.rs` mirrors. `IoState.closed` is a `std::atomic<bool>` in
  C++ and a plain `bool` in Rust: `AtomicBool::load` and `ptr::read_volatile`
  pull in panic paths in debug builds. `wrapping_shl` on small integers does too, through
  `unchecked_shl`'s precondition check; use a lookup instead. When Rust does need an atomic access (as for
  `ThreadData.status`), read with `fetch_add(0, SeqCst)` and write with
  `swap`: neither has an invalid-ordering panic branch.
- These IO methods bind straight to Rust with `gen.rust_binding`: `read`,
  `readpartial`, `read_nonblock`, `write`, `syswrite`, `write_nonblock`,
  `pwrite`, `pread`, `sysread`, `gets`, `readline`, `getc`, `getbyte`,
  `readbyte`, `each_byte`, `ungetc`, `ungetbyte`, `eof?`, `puts`, `print`,
  `putc`, `<<`, `seek`, `sysseek`, `tell`/`pos`, `pos=`, `rewind`, `stat`,
  `fcntl`, `fsync`, `fdatasync`, `close_on_exec?`, `isatty`,
  `advise`, `pid`, `lineno`, `lineno=`, `autoclose?`, `binmode?`, `sync`,
  `sync=`, `inspect`, `close`, `closed?`, `fileno`, `to_io`, `path`,
  `binmode`, `autoclose=`, `close_on_exec=`, `external_encoding`,
  `internal_encoding`, `set_encoding`, `initialize`, `dup`, `reopen`, `IO.pipe`,
  `IO.popen`, and `IO.try_convert`. C++ code
  that still calls `IoObject::close`, `binmode`, `set_close_on_exec`,
  `autoclose`, `set_nonblock`, `set_encoding`, `initialize`, or `try_convert`
  reaches the same Rust code
  through `nat_rust_io_*_operation`. `chomp:` and `exception:` arrive as binding
  keywords. Rust converts arguments, chooses the error (`IOError`,
  `EOFError`, `IO::EAGAINWaitReadable`/`WaitWritable`, `Errno`), and fills
  caller buffers while keeping their encoding.
- `IO.read`, `IO.write`, `IO.binread`, `IO.binwrite`, `IO.copy_stream`, and
  `IO.sysopen` are public Ruby methods in `src/io.rb` that open a `File` and
  forward the work. `IO.read` checks its keywords with
  `__rust_call__('nat_rust_io_read_options', options)`, and `IO.sysopen`
  opens the descriptor with `nat_rust_io_sysopen`, which raises `Errno` on
  failure.
- `IO.pipe` allocates and calls `initialize` rather than `IO.new`, as MRI
  does. `IO.popen` still starts the child with the C++ `popen2`. `pipe` and
  `popen` close their IOs after the block even when it raises.
  `lib/io/nonblock.rb` defines `nonblock?` and `nonblock=` with
  `__rust_call__`; it no longer needs `lib/io/nonblock.cpp`.
- The read-ahead buffer is a binary `StringObject` in `IoState.read_buffer`
  (C++ reaches it through the `IoReadBuffer` proxy). Line reads search it by
  bytes, ignoring encodings, and a limit that splits a character reads up to
  16 more bytes to finish it. Strings read from the stream use
  `IO#external_encoding`, which falls back to the default external encoding.
- Blocking reads make the descriptor nonblocking and wait in `select_read`,
  both in Rust, with the thread wake pipe in the set so thread interrupts
  still arrive (`nat_rust_thread_*` bridges). `IO.select`, `IO#wait`,
  `wait_readable`, and `wait_writable` use the same loop. `fd_set` is
  handled as a 1024-bit little-endian bitmap. C++ callers in
  `lib/socket.cpp` reach `select_read` through `IoObject::select_read`.
  `write` retries `EINTR` and `EAGAIN` until every byte is written.
- `puts`, `print`, `putc`, and `<<` call `write` dynamically, as MRI does,
  and read `$_`, `$,`, and `$\` as globals. `puts` prints a recursive array
  as `[...]` and falls back to `Kernel#to_s` when `to_s` doesn't return a
  String.
- `ENV` is a plain object whose methods live in `src/env.rb`. They use
  `__rust_call__` into `src/env_object.rs`, which wraps `getenv`,
  `setenv`, `unsetenv`, and `environ`, rejecting names and values with NUL
  bytes.
- `src/byte_buffer.rs` is a growable byte buffer outside the Ruby heap for
  Rust code that builds output before allocating a Ruby string.
- `src/random_object.rs` implements `Random` with MRI's Mersenne Twister,
  seeding (`init_genrand` for one key word, `init_by_array` otherwise),
  `genrand_res53` floats, and mask-and-retry integers, so seeded sequences
  match CRuby. The C++ cell holds the seed and an opaque generator pointer.
  Ranges with other endpoint types draw within `end - begin` and add the
  draw to `begin`.
- `src/encoding.rs` owns character decoding for every native encoding and
  dispatches on the native `Encoding` number. Rust string operations read a
  string's bytes and encoding number and decode in place, without calling
  back into C++. Each number maps to a family:
  UTF-8, fixed-order UTF-16 or UTF-32, single-byte, multibyte CJK, or dummy.
  The C++ `EncodingObject` is one concrete class that keeps the names and
  forwards character, codepoint, boundary, and property queries to Rust.
  An invalid UTF-8 sequence advances by the bytes read for codepoints and by
  one byte for character iteration. A lone UTF-16 surrogate is one invalid
  code unit. The UTF-16 and UTF-32 dummies decode codepoints through the
  fixed-order family named by a byte order mark.
- Encoding compatibility for strings, symbols, regexps, and encodings runs in
  Rust (`Encoding.compatible?` and the string operations that combine text).
  The bridge only reports a value's encoding.
- `src/encoding/single_byte.rs` holds the Unicode tables for single-byte
  encodings, including US-ASCII and ASCII-8BIT byte validity. It reports
  unimplemented mappings with markers the bridge turns into
  `NotImplementedError`.
- `src/array_packer.rs` implements `Array#pack` and parses the directives it
  shares with `String#unpack`, including whitespace, comments, counts, `*`,
  and the endianness and native size modifiers. Rust coerces each element,
  packs integers from the low bits of their two's complement form, and
  builds the output outside the Ruby heap. The bridge installs the bytes,
  encoding, and associated strings in the buffer and formats errors.
- `src/string_unpacker.rs` implements `String#unpack` and `unpack1`. String
  directives decode in two passes, counting bytes and then filling a string
  of that size. The bridge resolves `P` and `p` pointers through the
  string's associated strings and formats the unknown-directive error.
- `src/encoding/transcode.rs` runs the transcoding loop for
  `Encoding::Converter` and `String#encode`, including the newline and XML
  decorators, replacement, partial input, read-again bytes, and the output
  limit. It also converts replacement and inserted strings directly, and
  writes to a Rust `Bytes` buffer.
- `src/encoding/converter.rs` implements every `Encoding::Converter` method
  and `String#encode`/`encode!`, bound with `gen.rust_binding`. The
  converter's encodings, buffers, and error state live in the C-layout
  `ConverterState` inside `EncodingConverterObject`, which only marks them
  for the collector; null strings are empty. `String#encode` configures an
  allocated converter directly, so same-encoding conversions with options
  skip the initializer's check. C++ callers use `StringObject::encode`.
- `src/encoding.rs` holds every encoding's number and names
  (`ENCODING_NAMES`). At startup `nat_rust_define_encodings` creates the
  `EncodingObject`s through a C++ callback and defines `Encoding`'s
  constants with CRuby's `set_encoding_const` rule, so names like `SJIS`,
  `EucJP`, and `EUCJP` get the same constants as in MRI. Encoding's Ruby
  methods (`find`, `list`, `name_list`, `aliases`, `names`, `name`,
  `inspect`, the default encodings, `locale_charmap`) are computed from that
  table in `encoding.rs`'s `methods` module. The default, internal, locale,
  and filesystem encodings stay in `EncodingObject` statics behind
  `nat_rust_encoding_default`/`nat_rust_encoding_set_default`, since native
  code reads them directly.
- `src/encoding/multibyte.rs` decodes Shift_JIS, EUC-JP, and Big5 and
  converts codepoints using the WHATWG index tables in
  `src/encoding/cjk_tables.rs`, with CRuby's exceptions. Codepoints pack
  multibyte sequences big-endian. Stepping back a character follows Onigmo's
  `left_adjust_char_head`, since a trail byte can also be a lead or an ASCII
  byte.
- Rust computes the retained byte range for both sides of string trimming
  from decoded codepoints and copies or compacts the retained bytes. The
  native bridge validates the encoding, allocates the output for copies, or
  truncates the receiver and resets cached validity for in-place edits.
- Rust computes the suffix removed by chomp and chop. It handles newline
  pairs and paragraph mode at codepoint boundaries and reads the string
  after separator coercion. Both operations reuse the trimming write path.
- Prefix and suffix deletion use Rust's affix check and shared trimming
  write path. Rust computes the range from the receiver after string
  coercion and reports whether a bang method removed bytes.
- Rust resolves byte slice indices and widths, sharing signed index and
  range arithmetic with Array. It normalizes ranges against the original
  length and clamps the slice to the live bytes after endpoint coercion.
  Rust also resolves both byte splice ranges, checks their character
  boundaries, and copies the prefix, replacement slice, and suffix into a
  separate buffer. The native bridge allocates the buffer and installs it
  with the chosen encoding after the copy.
- Rust resolves single-byte indices for getbyte and setbyte. For setbyte,
  it keeps the resolved offset across value coercion and checks the live
  receiver before handing the edit to the native storage bridge.
- Rust computes and fills the output for repetition and justification.
  The bridge provides encoding compatibility and the destination string
  allocation.
- Rust builds the result for string addition and stages variadic appends
  before changing the receiver. The native bridge checks encoding
  compatibility, encodes integer operands, and appends bytes.
  Prepend shares the staging logic and uses the byte-splice write path
  to insert the prefix after coercion and validation.
- Rust validates the operands and builds the raw suffix for
  `String#append_as_bytes`. Integers contribute their low byte without
  Ruby dispatch. The append keeps the receiver's encoding.
- Rust resolves `String#insert` indices against the receiver's current
  character boundaries, including when coercion replaces ASCII contents with
  multibyte text. It checks bounds and frozen state before using the append
  or byte-splice bridge, which also supports inserting the receiver into itself.
- Rust reverses strings by decoding character boundaries forward and copying
  bytes directly into one destination buffer. The native bang method moves
  that buffer into the receiver and resets the cached encoding validity.
- Modules own Rust constant tables keyed by interned symbol identity.
  Included modules share their owner's table. A module copy gets its own
  table, with the original constant cells traced from both tables.
- Rust walks the qualified path for `Module#const_get` and returns checked
  exits from autoload and `const_missing`. The native bridge snapshots the
  path bytes and handles coercion, diagnostics, and callbacks.
- Hash defaults use an inline Rust payload in the C++ Hash cell. Rust copies
  the static value and proc together and traces both through the collector's
  visitor.
- HashKey cells hold an inline Rust payload for the key, value, and links.
  Rust advances iterators across removed entries and traces their order
  links so an active iterator can still reach a removed entry's successor.
- Hash block iteration tracks active cursors with a depth counter. Rust
  decrements it when iteration finishes or propagates a Ruby exit. Each
  advance reads the current order links after the callback. The cursor
  keeps the current cell address in a stack slot while Ruby can unlink it.
- The checked bindings for `Hash#each_pair`, `each`, `delete_if`, and
  `keep_if` release that cursor before returning a block exit. Rust
  selects the sized enumerator or the live traversal.
- `Hash#to_h`, `merge`, `merge!`, and `update` also return checked outcomes.
  Rust chooses the destination and releases source cursors before
  propagating conversion or block exits. The bridge allocates and duplicates
  Hash objects and performs Ruby coercion. Compiled Hash splats use the
  same checked merge path.
- Rust owns the Hash bucket array and probes cached hashes and entry links.
  It refreshes a probe after a Ruby equality callback changes the table.
  Rust updates the buckets and insertion order together when adding or
  removing a key. The table owns its identity mode and mixes tagged
  identities for nonnumeric keys in that mode. The C++ Hash cell traces
  the entry list.
- Hash copies reuse cached key hashes. Rehash recomputes them in a new
  table and installs that table after all Ruby callbacks succeed.
- Rust owns Array element buffer allocation, growth, copying, and movement.
  The descriptor is inline in the C++ Array cell. Rust visits only the
  initialized elements through the same checked visitor adapter as constants.
  Ported methods access the descriptor directly. The native entry point
  keeps the owning cell pointer on its stack for conservative GC. A callback
  can grow the buffer, so keep indices across Ruby calls.
- The checked `Array#map` and `Array#map!` bindings return block exits in
  Rust. Rust selects the sized enumerator, private copy, or in-place path
  and returns the resulting array through the same checked binding.
- `Array#each`, `each_index`, `reverse_each`, and `drop_while` also return
  checked block exits. The traversal and map bindings share checked
  `enum_for` dispatch. Only the enumerators that report a size receive a
  size block.
- Array filtering shares that enumerator bridge. Rust selects the private
  copy or in-place path and compacts in-place results before propagating
  an early block exit.
- Array and Hash `fetch` and `fetch_values` return checked fallback exits.
  Rust allocates and fills the result array for `fetch_values` and returns
  it only after all lookups succeed.
- Array and Hash `dig` use one checked binding. Rust calls the checked Hash
  lookup directly and dispatches nested `dig` methods with the remaining
  argument frame.
- Hash element reads and default procs return checked exits. Rust resolves
  jumps that belong to the current lambda during `Proc#call` and returns
  other exits to the caller. Hash default procs invoke the same checked
  path while preserving the dispatch to an overridden `Hash#default`.
- `send`, `__send__`, and `public_send` preserve their argument frame,
  block, and visibility rules when forwarding checked exits. Rust dispatches
  bound `Method` calls, including methods supplied by `method_missing`.
  Method-backed procs and `UnboundMethod#bind_call` use the same checked
  invocation.
- Rust shares its method probe between sends and `respond_to?`. It checks
  visibility and passes the interned name and visibility flag to
  `respond_to_missing?` on a traced argument frame. Runtime probes preserve
  overridden `respond_to?` methods and the BasicObject fallback.
- Missing-method dispatch uses a shared Rust path for heap objects and
  immediate values. It preserves their respective hook probes and forwards
  exits from probes and handlers to checked callers. Rust prepends the
  missing name while preserving keyword arguments and the block.
  Rust selects the diagnostic wording and returns the prepared
  `NoMethodError` as a checked outcome. The default handler and the
  fallback without a handler share this path and propagate exits from
  constructing the exception.
- Rust selects an object constructor from the class's instance type and the
  native constructor table. `Class#new` and `Class#allocate` share the checks
  for singleton classes, missing allocators, and constructors that require
  initialization. Rust class data holds the optional allocator hook, which
  belongs to the class that registered it. Rust runs the hook after
  construction and before private `initialize` for `Class#new`. The bridge
  calls native hooks that use the C++ Value ABI and returns checked outcomes.
- Rust drives `Kernel#dup`. It selects internal allocation for types with
  native `initialize_dup` methods and requests a native cell copy for other
  heap objects. It copies ivars before invoking the private hook through
  checked dispatch.
- Rust drives `Kernel#clone` and copies singleton classes before the checked
  `initialize_clone` hook. It applies the requested freeze policy after the
  hook. The bridge builds the Ruby keyword hash and applies chilled-string
  state when needed.
- Low-level cell copying selects a native copier from the source object's
  type in Rust. Rust copies singleton-class links as internal cells without
  running Ruby hooks, then applies the outer object's clone freeze policy.
- Objects hold a lazily allocated Rust instance-variable table keyed by
  interned symbol identity. Rust preserves bucket order, copies and drops
  the entries, and traces their names and values. The native object keeps the
  table pointer and applies Ruby's access and frozen-object checks.
- Compiled reads, writes, and `defined?` probes use checked instance-variable
  operations. LLVM propagates a frozen write's exit through protected
  regions, including a throw from the receiver's inspection method.
- Reflective instance-variable operations return checked outcomes as well.
  Rust orders name coercion and receiver checks, and the native bridge
  invokes Ruby coercion and applies the existing object access checks.
- Array and Hash comparisons track the ordered pair and comparison method
  in a Rust stack frame. The current fiber holds the head pointer. Rust
  restores it when the comparison returns or propagates a Ruby exit.
- Array and Hash digests reuse the fiber's recursion stack and combine
  component hashes in Rust with the existing seeds and wrapping arithmetic.
- Array and Hash inspection share the same recursion stack and checked
  string append operations. Their cursors read the live container after
  each Ruby inspection callback.
- `Array#join` uses the fiber's recursion stack and reads the live Array
  after each conversion. The bridge performs Ruby coercions and applies
  string encoding rules.
- `Array#product` stages converted operands in a traced Array. Rust checks
  the combination count, builds rows in order, and yields the completed
  rows for the block form.
- Rust shares the comparison path for `Array#min`, `Array#max`, and
  `Array#minmax`. The counted forms rank a private copy of the receiver
  and keep up to the requested number of results.
- Rust sorts a private Array copy so comparison cannot invalidate its
  indices. The bridge installs the sorted buffer for `sort!` after success
  and checks whether a comparator froze the receiver. For `sort_by!`, Rust
  reads the live receiver and caches each key once in a traced Array, then
  sorts the keys and values together.
- Each Rust collection owns and drains its mark worklist. The C++ visitor
  borrows an opaque handle while supplying roots and visiting cells through
  the virtual interface. The worklist grows outside the Ruby heap and can
  accept more cells while tracing children.
- Rust keeps mark bits for heap cells in a per-block bitmap, outside the
  native object's memory. Cells outside the managed heap, such as those
  embedded in other objects, use a temporary C++ header bit at the offset
  the bridge supplies. Rust clears those bits before resuming workers.
- Rust owns the heap block layout and walks allocator block chains and
  occupied slots. C++ checks virtual collectibility and destroys reclaimed
  cells. Rust updates occupancy and free lists around destruction, checking
  the block's current list membership afterward.
- Rust initializes each heap block's slot metadata and owns its free list
  and occupancy map. C++ constructs and destroys cells in place. Rust hides
  a slot from root scans before destruction and publishes it for reuse after
  destruction returns.
- Rust links blocks with free slots into a per-allocator list and removes a
  block when its last slot is allocated. Rust allocates aligned block memory
  and searches an address-sorted registry before the collector examines a
  potential root. Sweep follows a separate registration chain so adding a
  block cannot reorder the chain already being traversed.
- Rust selects the allocation size class, tracks heap-wide free capacity,
  and schedules automatic collection. The C++ heap holds an opaque handle
  to Rust's allocator state, address bounds, and registries. The bridge
  keeps the heap lock and the native allocation profiler.
- Rust owns the GC enable and exit-collection flags. Ruby's enable and
  disable methods use a single exchange to report the previous state.
- `GC.start` uses the shared argument validator and accepts `full_mark`,
  `immediate_mark`, and `immediate_sweep`. Each combination runs the same
  synchronous collection.
- C++ reads raw stack and register words and passes batches to Rust for
  validation against the block registries and occupancy maps. The ASan
  path still examines each word for a fake-stack pointer before filtering.
- Rust coordinates the collection cycle. C++ supplies the thread suspension
  and root gathering operations. On a tracing error, Rust clears partial
  marks and resumes workers before propagating the exit.
- The same Rust class-variable lookup serves reads and inherited writes.
  Rust also walks the ancestor chain to list the symbol-keyed tables in
  order, keeping the first occurrence of each name. Included module nodes
  forward to the owning module's table.
  Rust copies and traces the entries, and the bridge resolves the lexical
  scope and supplies ancestor links.
- Rust uses the same parameter table to reflect method and proc signatures.
  The bridge creates the Ruby arrays and interns parameter names.
- `send_with_arguments`, `top_level_constant`, and `read_global` in
  `rust_runtime.rs` give Rust ports general Ruby sends, constant lookups,
  and global reads without a dedicated bridge per call site.
- Rust raises `SystemExit` for `Kernel#exit`, `exit!`, and `abort` and the
  `Process` module functions. It converts the status with `to_int`, clears
  the at-exit handlers for `exit!`, and writes the abort message to
  `$stderr` before raising.
- `Kernel#p`, `print`, and `puts` send to `$stdout` from Rust. Rust forwards
  the native argument window, including a keyword hash, and stages inspected
  values for `p` in a Ruby array before pushing them as one frame.
- `Kernel#class`, `extend`, and `initialize_copy` run in Rust. `extend`
  checks every argument before extending in reverse argument order, as MRI
  does. `assert_not_frozen` and `ConversionError::WrongType` give Rust ports
  the shared frozen and "wrong argument type" errors.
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

When changing `ext/tm`, run its doc-comment tests from `ext/tm` with
`nix develop ../.. -c sh -c 'bundle install && bundle exec ruby test/all.rb'`
(the dev shell provides `LIBCLANG` for ffi-clang). Those tests build with
`-fsanitize=address`, and ASan binaries can hang on macOS under Nix; if every
test binary spins, run a copy of `test/inline_test.rb` without that flag.
