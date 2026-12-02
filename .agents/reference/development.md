# Development

## Build and Run

Use `nix develop` for the configured toolchain, or follow the README's manual setup. Match `.ruby-version` when selecting host Ruby.

- `bundle install`: install Ruby dependencies.
- `bundle exec rake`: build Natalie and dependencies.
- `bundle exec rake build_debug`: build with debug information and without optimization.
- `bundle exec rake bootstrap`: build the self-hosted compiler at `bin/nat`.
- `bin/natalie examples/hello.rb`: compile and run a script.
- `bin/natalie -c hello examples/hello.rb`: produce an executable.

For LLVM setup and commands, see [LLVM backend](llvm.md).

## Coding Style and Naming

Use two-space indentation for Ruby and four spaces for C. Follow `.editorconfig`, `.clang-format`, and `.streerc`; Ruby formatting uses Syntax Tree with a 120-column width. Rust uses rustfmt with `rustfmt.toml`. Run `bundle exec rake format` in the Nix shell, which pins all three formatters to the versions CI uses, reviewing the diff for unrelated changes.

Use snake_case Ruby filenames and methods, CamelCase classes, and existing neighboring Rust conventions. Keep instruction-specific backend generation in the instruction classes.

Formatting CI and the commit hook use the toolchain pinned by `flake.lock`.
Run formatting through `nix develop -c bundle exec rake format` to use the same
clang-format and Syntax Tree versions. Check the C formatter version with
`nix develop -c clang-format --version`; avoid the system formatter when it differs.
