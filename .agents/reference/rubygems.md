# RubyGems Integration

Natalie uses RubyGems during compilation to select gems and discover the
files it needs to include in an executable. At runtime, the executable uses
RubyGems to activate the selected versions and runs the compiled gem code.

## Shipped gems

- Rake stages the RubyGems source from `ext/rubygems` into `build/rubygems`
  and applies `ext/rubygems-patches/natalie.patch`.
- Most default gems come from pinned submodules in `ext/`. StringIO uses
  Natalie's own gemspec and Ruby implementation in `ext/stringio/` with
  native methods in `src/stringio.rs`. Rake stages default gem features
  under `build/stdlib/lib` and generates on-disk and embedded gemspecs.
- Bundled gems are ordinary installations under `build/bundled-gems`. Rake
  downloads their packages using the checksums in `ext/bundled-gems/manifest`.
  The resolver includes this directory in its default gem search path. An
  explicit `GEM_PATH` controls that search path.

## Compile-time Bundler setup

For the default `bundler/setup` feature, the macro expander asks
`natalie-bundle --natalie-resolve` to run upstream `Bundler.setup` in a child
process. The helper returns the selected specifications and load paths.
Keep Gemfile evaluation, lockfile validation and version selection in Bundler.
The compiler uses the real setup feature path for require-once tracking and
substitutes a call to `Gem.activate_natalie_bundle` for its runtime body.
Explicit load paths still win over gems. Test fixtures run under `bundle exec`
should override both `BUNDLE_GEMFILE` and `BUNDLE_LOCKFILE`.

## How `require 'pp'` becomes native code

With the shipped gems and no overrides, this command selects the default
`pp` gem and its dependency `prettyprint`.

```sh
bin/natalie -c demo -e 'require "pp"; pp({ answer: 42 })'
./demo
```

```mermaid
flowchart TD
    A["Compiler expands require 'pp'"] --> B{"Earlier load path<br/>supplies pp?"}
    B -- Yes --> C["Use that file"]
    B -- No --> D["Resolver selects pp and prettyprint"]
    D --> E["Compiler includes the selected feature<br/>and emits gem activation with selected gemspecs"]
    E --> F{"Can the compiler reuse<br/>the RubyGems archive?"}
    F -- Yes --> G["Pass the RubyGems static archive<br/>to the native linker"]
    F -- No --> H["Compile RubyGems from source<br/>and pass the resulting objects to the linker"]
    G --> I["Link demo with the program objects"]
    H --> I
    I --> J["Run demo<br/>Initialize RubyGems, activate pp and its dependency,<br/>then load pp and print the hash"]
```

The macro expander checks the load path when expanding a static `require`.
For a feature supplied by a default gem, it gives earlier load paths a chance
to override the staged file before asking the resolver to select a gem. A
static `gem` call uses the same resolver with explicit version requirements.
The resolver returns the feature path and the selected gemspecs. The compiler
embeds the gemspec metadata in a call to `Gem.activate_natalie_spec`.
[Macro expander](../../lib/natalie/compiler/macro_expander.rb) ·
[Runtime activation](../../lib/rubygems/defaults/natalie.rb)

## Resolver process and gemspec evaluation

`GemResolver` starts the helper synchronously for uncached lookups and reads
its result from a temporary file. The MRI-hosted compiler runs the helper
source with MRI and the upstream RubyGems checkout. The self-hosted compiler
runs `build/natalie-gem-resolve`. Both pass the gem search environment and
the versions previously selected in this compilation.
[Compiler caller](../../lib/natalie/compiler/gem_resolver.rb) ·
[Resolver helper](../../exe/natalie-gem-resolve)

The helper uses RubyGems stubs to narrow down candidates before evaluating
gemspecs. It uses RubyGems for activation and dependency resolution. In the
self-hosted helper, default gemspecs are already embedded. For other specs,
`GemspecLoader` loads a shared library with FFI and invokes its initializer
to obtain a fresh `Gem::Specification`.

Installation validates the generated gemspec by compiling it with
`--disable-gems`. When the installed source matches, the post-install hook
saves that library and its metadata under `GEM_HOME/specifications/natalie/`.
Uninstall removes the pair. The loader checks the spec path and contents,
compiler binary, platform and library digest before reuse. Missing or stale
libraries for installed specs with RubyGems stub headers are rebuilt on demand.

After extracting a Ruby-platform gem, `gem` and `bundle` look up its version
in the patch index. The installer uses `curl` to fetch the index once per
command and to download matching patches. It checks each patch with `patch`
and applies it before building native extensions or precompiling Ruby code.
[Gem patch repository](https://github.com/natalie-lang/gem-patches)

Each compilation uses private copies so replacing an artifact does not
affect a loaded library. If the installation is read-only, the bounded
cache holds the library instead. `--clear-cache` only removes those fallback
copies. [Gemspec loader](../../lib/natalie/gemspec_loader.rb)

## Archive validation and linking

Release bootstrap runs the `rubygems_cache` Rake task. It uses stage 1 to
compile the staged RubyGems code with a temporary `GEM_HOME` and the default
gem search path. It publishes two files under `build/rubygems-cache/`.

- `rubygems-<digest>.a` is a static archive of compiled objects.
- `manifest.json` names the archive and records compiler and toolchain
  identity, input digests, feature lookups, gem resolutions, and native
  link inputs.

When the compiler first needs RubyGems for an eligible release executable,
it checks the manifest and input files, then repeats the recorded feature
lookups and gem resolutions in the current environment. On a hit it marks
the archived RubyGems files as precompiled. The linker puts the archive after
the program objects so their symbol references can pull in the required
archive members. The resulting executable contains the linked RubyGems code.
On a miss or bypass, compilation proceeds from source.
[Archive implementation](../../lib/natalie/compiler/rubygems_cache.rb) ·
[Native linker](../../lib/natalie/compiler/native_build/linker.rb)

The installer ships the current archive with a manifest relative to the
installation root. File entry point symbols for shipped code use relative
paths. The consuming program supplies the archive's source locations and
loaded feature paths at link time. Installed archives use the shipped
compiler fingerprint and platform instead of the build host's LLVM and SDK
paths. Source digests and resolution checks still apply after relocation.

### Batched resolution checks

The compiler collects an ordered batch of recorded resolutions that need
fresh lookups. Each request carries the expected result and the version locks
that should hold at that point in the sequence. The compiler builds those
locks tentatively from earlier recorded results.

The self-hosted helper reads the RubyGems stub index once per batch when
all gemspecs have stub headers. It can verify a dependency-free default gem
directly if it is the only candidate and matches the lock, feature path and
recorded specification. Other requests fork a child to resolve and compare
the result. If any gemspec lacks a stub header, the scan also stays in the
child because reading it may execute Ruby. Gem activation, changes to
`$LOAD_PATH`, and gemspec evaluation are isolated per request.

The helper reports the first mismatch or completes the batch, then exits.
The compiler retains the tentative resolutions and locks on success and
restores its original state on failure. An installed `ostruct` that wins over
the bundled version is one example of a change that invalidates the archive.

## Inspecting the cache

With a release compiler bootstrapped in the development environment, use a
trace file to see whether a compilation reused the archive.

```sh
trace=$(mktemp)
NAT_RUBYGEMS_CACHE_TRACE="$trace" bin/natalie -r rubygems -e 'nil'
cat "$trace"
```

Each trace line starts with `hit`, a miss reason, or a bypass reason. When
details are available, a tab separates the event from a JSON object. A hit
records the archive path, the number of precompiled Ruby files, the recorded
lookup and resolution counts, and the time spent in validation and resolution
replay in milliseconds. A feature lookup miss shows the paths the compiler
expected and found. CI groups events using the first field.

Release eval units can reuse the same archive. Debug builds and explicit
object or shared library outputs bypass archive reuse. The integration
tests cover reuse and fallback when the load path or gem resolution changes.
[RubyGems tests](../../test/ruby/rubygems_test.rb)
