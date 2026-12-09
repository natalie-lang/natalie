# Development

## Build and Run

Use `nix develop` for the configured toolchain. Without Nix, match `.ruby-version` when selecting host Ruby.

- `bundle install`: install Ruby dependencies.
- `bundle exec rake` builds and selects stage 1. The default build mode is release.
- `bundle exec rake build_debug stage1` builds it with debug information and without optimization.
- `bundle exec rake stage2` rebuilds the compiler with stage 1 and selects stage 2.
- `bin/natalie examples/hello.rb` compiles and runs a script.
- `bin/natalie -c hello examples/hello.rb` produces an executable.
- `ruby exe/natalie` runs the stage 0 compiler under MRI.

For LLVM setup and commands, see [LLVM backend](llvm.md).

## Coding Style and Naming

Use two-space indentation for Ruby and four spaces for C. Follow `.editorconfig`, `.clang-format`, `.streerc` (Syntax Tree, 120 columns), and `rustfmt.toml`. Run `bundle exec rake format` in the Nix shell and review the diff for unrelated changes. The shell pins clang-format, rustfmt, and Syntax Tree to the versions CI and the commit hook use, so avoid a system formatter that differs.

Use snake_case Ruby filenames and methods, CamelCase classes, and existing neighboring Rust conventions. Keep instruction-specific backend generation in the instruction classes.
