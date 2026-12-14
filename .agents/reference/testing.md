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
the test code. The MRI-hosted `test/ruby/natalie_test.rb` harness also runs each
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

`test/all.rb` builds `test/support/mspec_setup.rb` and its dependencies
once per suite run as `build/test/mspec.so`. The ruby/spec and Natalie
test runners put `test/support/precompiled` first on Natalie's load path.
Each test executable loads the library into its own runtime. This keeps
MSpec, RubyGems and the harness's default gems out of the per-file build.
Requires in the test itself still go through normal compilation. Standalone
runs and MRI comparisons load the same setup from source.

After building a compiler stage, run focused specs with
`bin/natalie -Itest/support -rspec spec/core/string/strip_spec.rb`
or host integration tests with `bundle exec ruby test/ruby/argv_test.rb`.

Run the expected-passing suite with `bundle exec rake build_release test`.
The task uses the stage selected by `bin/natalie` and defaults to stage 1
on a fresh checkout. Set `NAT_BINARY=exe/natalie`
to test with the MRI-hosted compiler.
See [Running spec selections](llvm.md#running-spec-selections) for parallel runs
and per-file deadlines.
