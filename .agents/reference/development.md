# Development

## Build and Run

Use `nix develop` for the configured toolchain. Without Nix, match `.ruby-version` when selecting host Ruby.

- `bundle install`: install Ruby dependencies.
- `bundle exec rake build_release bootstrap` builds the self-hosted compiler at `bin/nat` with release optimizations.
- `bundle exec rake build_debug bootstrap` builds it with debug information and without optimization.
- `bin/nat examples/hello.rb` compiles and runs a script.
- `bin/nat -c hello examples/hello.rb` produces an executable.
- `bin/natalie` runs the compiler under MRI for bootstrap diagnostics.

For LLVM setup and commands, see [LLVM backend](llvm.md).

## Coding Style and Naming

Use two-space indentation for Ruby and four spaces for C. Follow `.editorconfig`, `.clang-format`, `.streerc` (Syntax Tree, 120 columns), and `rustfmt.toml`. Run `bundle exec rake format` in the Nix shell and review the diff for unrelated changes. The shell pins clang-format, rustfmt, and Syntax Tree to the versions CI and the commit hook use, so avoid a system formatter that differs.

Use snake_case Ruby filenames and methods, CamelCase classes, and existing neighboring Rust conventions. Keep instruction-specific backend generation in the instruction classes.
