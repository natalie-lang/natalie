# Natalie Agent Guide

Natalie compiles Ruby ahead of time with LLVM and runs it on a Rust runtime.
`ruby exe/natalie` runs the stage 0 compiler under MRI. `rake stage1` (also
the default) and `rake stage2` build the corresponding self-hosted compiler
and select it at `bin/natalie`.

Read the relevant reference documents before making changes. Paths and commands
in these documents are relative to the repository root unless stated otherwise.

## Task Routing

- [Project structure and architecture](.agents/reference/architecture.md): compiler, runtime, libraries, and repository layout.
- [Development](.agents/reference/development.md): toolchain, build/run commands, coding style, and formatting.
- [Testing](.agents/reference/testing.md): ruby/spec, Natalie tests, focused runs, and regression coverage.
- [Ruby spec porter](.agents/skills/ruby-spec-porter/SKILL.md): select and import upstream specs, fix compatibility gaps, and handle `NATFIXME` cases.
- [LLVM backend](.agents/reference/llvm.md): compiler files, build and debug flags, cached builds, objects and shared libraries, and the status/payload exit protocol.
- [RubyGems integration](.agents/reference/rubygems.md) covers gem selection, gemspec evaluation, and the precompiled RubyGems archive.
- [Native code](.agents/reference/native-code.md): Rust extensions, native macros, and C glue.
- [Runtime](.agents/reference/rust.md): values, garbage collection, typed handles, threads, native bindings, and checked Ruby control flow.
- [Commits and pull requests](.agents/reference/contributing.md): commit conventions, review expectations, and project direction.
