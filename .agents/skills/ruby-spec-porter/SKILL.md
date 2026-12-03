---
name: ruby-spec-porter
description: Select, import, or finish porting upstream ruby/spec examples for Natalie. Use when asked to bring over specs, resolve porting failures, or revisit NATFIXME markers in imported specs.
---

# Ruby Spec Porter

Run commands from Natalie's repository root. Read the [testing guide](../../reference/testing.md) for harnesses and regression placement. Consult the [LLVM](../../reference/llvm.md) or [Rust runtime](../../reference/rust.md) guide when a failure points to that layer.

## Select and import

1. Use the requested spec or upstream revision when given. Otherwise consult [spec/TODO.md](../../../spec/TODO.md) for missing or partial ports, with `../ruby_spec` as the upstream source. For a partial port, look for `NATFIXME`, `xit`, and `xdescribe` in the relevant local specs. Favor coverage for existing behavior and fixes that unlock related examples. Record the upstream revision used.
2. Copy the target file and any missing shared examples or fixtures to their matching paths under `spec/`. Preserve Natalie's spec helper and review existing local dependencies before replacing them. Run affected consumers if a shared file changes.
3. Run the imported file to identify blockers. When the expected behavior or version guard is unclear, run the original upstream file under the matching MRI version. Keep the upstream descriptions, bodies, expectations, and guards wherever possible.

## Resolve failures and keep partial coverage

- Fix in-scope Ruby semantics in `src/` or `lib/`, lowering and compile-time loading in `lib/natalie/compiler/`, and MSpec integration in `test/support/spec.rb`. Reuse existing implementation and harness helpers. Keep Natalie-specific regression tests under `test/`.
- Use `NATFIXME` for reproducible failures the compiled program can catch. This is also appropriate for long-lived ahead-of-time limitations, such as evaluating a string available only at runtime. A port can land with those markers while its other examples run. Wrap the smallest failing operation or example body, describe the specific limitation, and match the observed exception class (`SpecFailedException` for an MSpec expectation failure). Supply `message:` when a stable substring or regexp distinguishes the intended failure. Use `condition:` for a known failure that affects only some configurations. An active marker reports an error when its block succeeds on Natalie, so remove resolved markers and rerun the examples.

  ```ruby
  it 'evaluates source supplied at runtime' do
    source = ['40', '2'].join(' + ')
    NATFIXME 'eval() requires a static string', exception: TypeError, message: 'eval() only works on static strings' do
      eval(source).should == 42
    end
  end
  ```

- If the ahead-of-time compiler rejects an example before its block can run, pass the source to `NATFIXME` as a quoted heredoc. Supply a stable compiler diagnostic via `message:`. The harness checks the source in a separate compiler process without executing it. Keep the upstream body in the heredoc, then restore it to the example when the marker reports that compilation succeeds. The source compiles as a standalone file, so include any dependencies required at compile time. See `spec/language/delegation_spec.rb` for an example.
- Investigate crashes, hangs, or data corruption before relying on a skip. Defer importing a file when no meaningful coverage can run.
- Keep MRI as the semantic reference. Avoid implementing Natalie behavior by delegating to MRI.

## Verify the port

```sh
bin/natalie -Itest/support -rspec spec/core/string/strip_spec.rb
bundle exec ruby tools/llvm_spec_runner.rb --jobs=4 --timeout=120 'spec/core/string/*_spec.rb'
bundle exec rake test
```

Use the first command for a focused run and the LLVM runner for related files or failures that may hang. The normal test suite discovers every `*_spec.rb` under `spec/`. For a spec-only port, run the imported specs and any affected consumers of shared files. If compiler, runtime, or harness behavior changes, run the relevant focused tests and the normal suite. Check that substantive examples actually ran and note any skipped or expected-failing cases.

Remove redundant cases under `test/` after verifying equivalent coverage in the ported specs. Follow the [testing guide](../../reference/testing.md) for deciding which cases to keep.

Diff the copied specs and dependencies against the upstream revision. Explain each remaining local adaptation and report the reason for any deferred coverage. Follow the [contribution guide](../../reference/contributing.md) if asked to commit.

Run `ruby tools/sync_spec_todo.rb` to refresh the tracker after a port or upstream sync. Mark a file `[x]` once it matches upstream, runs at least one example successfully, and has no known failures in its examples or shared setup. Tracker-only updates do not need a spec run.
