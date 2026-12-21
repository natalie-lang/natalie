# Runtime

The runtime is a `no_std` crate rooted at `src/runtime.rs`. Rake compiles it
with `rustc` to a native object and emits crate metadata for extensions. The
runtime library also includes LLVM-compiled Ruby files from `src/`, C platform
helpers, and bundled dependencies.

## Build and layout

- Declare new runtime modules in `src/runtime.rs` and add their source
  files to the runtime object's prerequisites in `Rakefile`.
- Group builtins by their Ruby class or module. Shared helpers for sends,
  constant and global lookup, and checked outcomes live in `src/runtime.rs`.
- Use C helpers for platform services such as stack and register scanning,
  pthread operations, signals, minicoro, and constants from system headers.
- Check debug and release builds when adding low-level operations. The runtime
  links as an object, so operations that pull in Rust panic machinery can fail
  at link time. Debug precondition checks can introduce such references even
  for operations such as `slice::from_raw_parts` and `wrapping_shl`.

## Startup

`src/bootstrap.rs` builds the class hierarchy, platform constants, standard IO
streams, and special globals, then installs the native method bindings. Until
the bindings are installed, bootstrap code constructs strings from bytes and
uses direct runtime operations.

`nat_rust_main` in `src/top_level.rs` calls the bootstrap, runs the builtin Ruby
initializers listed in `build/generated/builtin_files.rs`, records the default
coercion hooks, and finishes setting up the main thread and signal handlers.
The builtin files initialize in alphabetical order. Top-level code in one file
can use methods defined by files that have already initialized.

## Values and the collector

- `Value` in `src/value.rs` is a tagged machine word. Fixnums, nil, true, and
  false are immediate values. Heap values point to cells. Values cross the C
  ABI in this form, and runtime cells such as environments and blocks cross as
  plain pointers; Rust takes them as typed handles (see below).
- Cells have a kind tag. Object cells have a common header followed by the
  object's payload. Each object family owns its payload and is registered in
  `object::allocator_for` and, where applicable, `object::copier_for`.
  Allocation zeroes cells. Tracing must tolerate partially initialized fields.
- `src/gc.rs` owns the mark-and-sweep collector. It scans stacks and saved
  registers of Natalie-managed threads conservatively and traces the runtime's
  explicit roots. `src/gc_roots.c` batches raw words for the collector to
  validate against heap block registries and occupancy maps.
- Trace new Ruby references through the appropriate cell-kind or object-type
  dispatcher. Mark with `nat_rust_visit_value` or `nat_rust_visit_cell`.
  Heap blocks have separate occupancy and mark bitmaps. Sweep snapshots the
  occupied, unmarked slots before calling destructors that may allocate.
  Objects with no native resources can skip cleanup. Update
  `object::needs_cleanup` if one of those types acquires native storage.
  Stack-allocated environments use a temporary header bit that is cleared
  before threads resume.
- Any registered Ruby thread can collect under the GC lock. It suspends
  the other threads during root scanning and marking, then resumes them
  before sweeping. Explicit collections and collections triggered by
  backing memory pressure finish all cleanup synchronously.
- With at least 16,384 live cells at the previous collection and two
  or more CPUs, the collector can share marking with one persistent
  pthread. It starts the helper before suspension and falls back to
  serial marking in forked children. Both participants claim batches
  of 64 roots, traverse private stacks and claim heap marks atomically.
  Keep `gc::parallel_traceable` limited to read-only tracing that needs
  no runtime locks, callbacks, allocation or Ruby thread state. The
  collector handles stack marks and all deferred tracing after the
  helper finishes, before processing weak references or resuming Ruby.
- A thread starts with up to 16 small slots per size class. For types
  that workers can sweep locally, it then takes the free list of one
  block per refill. Free slots carry the reservation
  tag so the collector can transfer an entire list without rewriting it.
  Allocation clears the requested payload before initialization. Use
  `Gc::allocate_initialized` for prebuilt payloads. The initializer runs with
  exclusive access to the slot and must only write the payload. The owner
  publishes the object tag last. Unused slots have no references or destructor.
  The collector revokes all lists before marking.
- Automatic collections can publish full blocks in per-size pools after
  marking and trimming. A worker holding local access can claim a block,
  sweep its dead cells and reserve those slots without the GC lock.
  The collector drains unclaimed blocks and waits for in-flight sweeps
  before inspecting the heap or starting another mark phase. Pool links
  stay immutable until all local access has quiesced at the next pause.
  Only opt a type into local sweeping if cleanup touches exclusively owned
  storage and cannot take runtime locks, call Ruby or allocate GC cells.
  Review `gc::allocate_initialized` and `gc::try_allocate_cell` when changing
  destructors. Other types use separate small batches and force collector
  cleanup for the entire block until it empties.
- Private argument stack copies use `thread_object::edit_arguments`. The
  collector reserves every other stack before suspending any thread. Never
  acquire the GC lock, allocate GC cells, run Ruby, or switch fibers inside
  that guard. Copies from Ruby arrays use the source array's storage guard
  to protect both the source and the stack during the copy.
- Use `gc::StorageLock` for short operations on array, hash, and string
  storage. A local borrow excludes collection and competing access. Never
  take another lock, allocate a GC cell, call Ruby, or switch fibers under
  it. `with_pair` releases the first borrow if it cannot take the second.
  Use `scoped` for compound operations under the recursive GC lock. Use
  `share` when a native pointer can escape the borrow.
- Captured Ruby locals share a stable cell. Its first eight values are
  atomic slots. The growable tail uses the GC lock. Reads and writes are
  individually synchronized, but a Ruby read-modify-write still needs a mutex.
- Keep an object's owner reachable while borrowing its memory across a
  possible collection. A Ruby callback can resize or replace storage. Retain
  indices or rooted values and read the current storage after the callback.
  `Gc<ArrayObject>` methods such as `get(index)` read the current storage on
  each call; in Hash, `entry` returns a copy and `HashIteration` blocks new
  keys while iterating.

## Typed handles

Code above the object and module internals reaches GC cells through handles,
not raw pointers. The `unsafe` that reads a cell's fields stays inside the
handle's methods.

- Ruby objects use `Gc<T>` (`src/object.rs`). A type that needs methods of its
  own gets a newtype named after it, such as `SymbolRef(Gc<SymbolObject>)`,
  `ModuleRef`, `RegexpRef`, `ThreadRef`, or `RandomRef`. Other types use
  `Gc<T>` directly.
- Runtime-only cells use `CellRef<T>` (`src/gc.rs`) through an alias named
  after the cell: `EnvRef`, `BlockRef`, `MethodRef`, `ConstantRef`.
- Name the conversions the same way on every handle: `from_value(Value) ->
  Option<Self>` checks the type, `expect(Value)` aborts on a mismatch, and
  `expect_ptr(*const c_void)` does the same for a pointer from native code.
  `value()` returns the `Value`, `as_ptr()` the typed pointer, and
  `as_void()` an untyped one.
- Functions that require the GC lock take a `&GcLock` parameter instead of
  documenting it, so the caller proves it holds the lock. Accessors that lend
  a cell's tables (`ModuleRef::with_constants`, `with_methods`) work this way.

## Arguments, calls, and exits

- Compiled code calls `nat_llvm_*` entry points in `src/llvm_runtime.rs`.
  Fallible entries return a `Status` and write a payload. Decode it according
  to the status and operation. Rust code uses `RubyResult<T>` and propagates
  Ruby exits with `?`. Preserve the exception or jump payload so callers
  observe its identity and destination. See [LLVM backend](llvm.md#runtime-semantics)
  for the generated control flow.
- Arguments are stored on the current fiber's argument stack. `args::Args`
  owns a frame and restores its starting offset on drop. `args::NativeArgs`
  is a borrowed frame: entry points convert compiled code's pointer once with
  `args::frame`, and Rust passes `&NativeArgs` from there. `MethodArgs<'a>`
  borrows one too. Use offsets across appends, which may relocate the backing
  buffer. Removing a trailing keyword can shorten the argument window without
  shortening the stack; copy that window into a fresh frame when forwarding it.
- Use `send_with_arguments`, `top_level_constant`, and `read_global` for
  checked sends and lookups. `top_level_constant` checks Object's own table
  before dispatching through constant lookup, which itself needs Object.
- Use `errors::raise` with a constant path such as `c"ArgumentError"` and
  `Part` values for error text and Ruby representations. Use
  `errors::raise_name_error` to set the error's `name`. Warnings go through
  `errors::warn`, `verbose_warn`, or `deprecation_warn`.
- Use `block::closure_env`, `block::checked_block`, and `block::closure_value`
  for native blocks with captured values. `block::sized_enumerator` provides
  size callbacks for `enum_for`. Methods that set caller-local globals such as
  `$~` and `$_` must use `env::caller_environment` for the intended Ruby frame.

## Native method bindings

Use `gen.rust_binding` in `lib/natalie/compiler/binding_gen.rb` to install a
Ruby method implemented in Rust. It generates `build/generated/bindings.rs`,
including wrappers that validate arity and extract declared keywords before
calling the implementation.

Write a body with the signature
`fn(EnvRef, Value, MethodArgs, Keywords, Block) -> RubyResult<Value>` and
export it with `rust_method!(symbol, body)` from `src/rust_method.rs`.
`MethodArgs::get` reads missing arguments as nil. `Keywords::get` distinguishes
an absent keyword from a passed false or nil value. Use `kwargs: true` for
an open keyword hash and `pass_block: true` to receive a caller-supplied block.
Use `ruby_method_type: :class` for singleton methods or `module_function: true`
for a private instance method with a public singleton copy.

Keep Ruby-visible methods, constants, and instance variables aligned with MRI.
Use a native binding for a builtin implemented in Rust, or a native macro
when Ruby owns the control flow. See [Native code](native-code.md) for
`rust_call!`, Rust extensions, and C sidecars.

## Threads and fibers

Instance variable reads and writes to known shapes can borrow the receiver's
stripe in `src/instance_variables.rs`. New transitions are published under
the GC lock. Object copies and reflective operations take the GC lock and
exclude local access to the affected stripes. Fork and collection reserve
each thread's local guard before inspecting the heap.

`src/thread_object.rs` manages pthreads, thread attachment, interrupts, and
mutexes. `src/thread_platform.c` holds OS thread state, saved registers, and
sleep synchronization. Stop-the-world uses Mach thread APIs on macOS and a
SIGUSR1/SIGUSR2 handshake elsewhere. `src/thread_locals.c` tracks the current
thread, argument stack, and exception being raised.

`src/fiber_object.rs` and `src/fiber_switch.c` manage minicoro coroutines and
the ASan stack-switch hooks. Keep stack-end markers pointer-sized and aligned
for conservative scanning. A Ruby exception at a fiber's root is propagated
to its resumer. A return that would escape the fiber becomes a LocalJumpError.

Thread interruption uses checkpoints in compiled loops and blocking native
operations. `sleep` can acquire the interrupt lock while holding the sleep
lock, so interrupt delivery must respect that order. A thread waiting to
reacquire a contended mutex must report itself sleeping, including during
`Mutex#sleep`, so `Thread#status` reflects the wait.

A new detached pthread waits for its creator to register the Ruby thread
before it attaches to the heap. Ruby joiners wait on the target's exit
condition. Preserve the interrupt generation check before waiting and use
one monotonic deadline across retries. Blocking IO uses a lazy wake pipe per
thread. An interrupt targets its owner, while closing an IO wakes selectors
so they can check whether their descriptors closed.

`src/thread/queue.rs` protects the FIFO and its reader and writer lists with
a storage guard. Register a waiter before sleeping. Publish its wake flag
under the guard, then release the guard before taking the sleep lock to
signal. Trace the buffered values and both waiter lists. The fork generation
lets a child discard inherited waiters without losing buffered values.

## Verification

Run `nix develop -c bundle exec rake stage1`. Run the affected
ruby/spec files with both `ruby exe/natalie` and `bin/natalie`. When changing a shared
callback path, exercise normal returns, exceptions, `ensure`, and non-local
exits as applicable. Use the relevant `test/ruby/runtime_*_test.rb` files for
callbacks that mutate arguments, run GC, or throw during native operations.
See [Testing](testing.md) for regression test placement.
