# Testing

Prefer imported ruby/spec coverage that matches MRI behavior. Use `NATFIXME` for known unsupported cases instead of commenting out tests. Name specs `*_spec.rb` and custom tests `*_test.rb`. Host integration tests use Minitest.

Use a `NATFIXME` block for runtime failures. For an example that fails to
compile, pass its source as a quoted heredoc and match the compiler diagnostic
with `message:`. Natalie checks the source with `--emit-llvm` in a separate
process. When compilation succeeds, move the source back into the example so
its assertions run.

Keep files under `spec/` aligned with upstream ruby/spec. Put Natalie-specific
regression cases and other custom tests under `test/`; do not add them to the
imported spec files. Existing `NATFIXME` markers may be removed when their
upstream examples pass.

Remove redundant cases under `test/` once ported ruby/spec examples exercise
the same behavior and edge cases. Run the replacement examples on Natalie and
confirm they pass without `NATFIXME` or skips for that coverage. Keep any
distinct regression, compiler, native ABI, or integration coverage in `test/`.

Put self-contained runtime regressions in `test/natalie`, where Natalie runs
the test code. The `test/ruby/natalie_test.rb` harness also runs each
file under MRI and compares output, unless the file has a `# skip-ruby` marker.
Use `test/ruby/runtime_*_test.rb` when a runtime regression needs separate
compilation, generated source fixtures, or a native ABI probe. Use
`test/ruby/compiler_test.rb` for compiler behavior and generated code, including
tests that also run the generated program.

Use MRI as the semantic reference. Fix runtime or compiler bugs exposed by
comparisons rather than matching incorrect behavior. Remove resolved
`NATFIXME` markers and keep regression coverage.

The spec suite uses MSpec from `ext/mspec`. Initialize it with
`git submodule update --init ext/mspec` if it is missing.

`rake test` builds the compiler and installs `test/Gemfile` with
`(cd test && ../bin/bundle install)`. Run `bin/natalie test/all.rb` to
repeat the suite. The launcher selects the shard and passes its test
files as static `-r` arguments to Natalie. The worker in
`test/support/test_runner.rb` configures Minitest and builds
`test/support/mspec_setup.rb` once per suite run as `build/test/mspec.so`. The ruby/spec and Natalie
test runners put `test/support/precompiled` first on Natalie's load path.
Each test executable loads the library into its own runtime. This keeps
MSpec, RubyGems and the harness's default gems out of the per-file build.
Requires in the test itself still go through normal compilation. Standalone
runs and MRI comparisons load the same setup from source.

After building a compiler stage, run focused specs with
`bin/natalie -Itest/support -rspec spec/core/string/strip_spec.rb`
or host integration tests with `MT_NO_PLUGINS=1 bin/natalie test/ruby/argv_test.rb`.

Run the expected-passing suite with `rake build_release test`.
The task uses the stage selected by `bin/natalie` and defaults to stage 1
on a fresh checkout. Set `NAT_BINARY=exe/natalie`
to test with the MRI-hosted compiler.
See [Running spec selections](llvm.md#running-spec-selections) for parallel runs
and per-file deadlines.

## CI test shards

The Test workflow plans three Linux shards and four macOS shards. Each
platform runs every host test file once. The two Minitest drivers load on
every shard and register only the assigned ruby/spec and Natalie files.

The planner reads `timings-*` artifacts from the last successful Test push
to `master`. Each platform has separate estimates in seconds. Serial tests
contribute their full elapsed time. Parallel tests contribute elapsed time
divided by the Minitest worker count. Host files sum their cases.

Within each platform, the planner assigns host files first, then individual
spec and Natalie files. Each pass places the longest files on the lightest
shard first. New files use the median for their pass. Without history the
planner distributes files by count with a fixed shuffle seed.

To reproduce a shard, download the workflow's `assignments` artifact or
generate a plan locally. An empty history directory works for a first run.

```sh
mkdir -p build/history
ruby spec/support/split_specs.rb build/history build/assignments
NAT_TEST_SHARD=build/assignments/linux-group1.json \
  NAT_TEST_TIMINGS=build/history/linux-group1.json rake test
```

Without `NAT_TEST_SHARD`, local runs keep the usual full suite and `GLOB` behavior.
