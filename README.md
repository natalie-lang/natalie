# Natalie

[![GitHub build status](https://github.com/natalie-lang/natalie/actions/workflows/test.yml/badge.svg)](https://github.com/natalie-lang/natalie/actions?query=workflow%3ATest+branch%3Amaster)
[![MIT License](https://img.shields.io/badge/license-MIT-blue)](https://github.com/natalie-lang/natalie/blob/master/LICENSE)
[![justforfunnoreally.dev badge](https://img.shields.io/badge/justforfunnoreally-dev-9ff)](https://justforfunnoreally.dev)

Natalie is an ahead-of-time Ruby compiler written in Ruby with a runtime written in
Rust. LLVM provides the compiler backend.

Natalie aims to be compatible with Ruby 4.1 in every way possible, with some
limitations since what we compile has to be known before the program runs. Many of
Ruby's dynamic and metaprogramming features are available in Natalie, and with some minor
modifications, many gems and programs compile and run. Natalie's gem installer applies
[compatibility patches](https://github.com/natalie-lang/gem-patches) automatically
for selected gem versions.

As of December 2026, 92 of the top 100 gems work with Natalie.

## Benefits

- **Ship a native executable.** Compile a Ruby application with `natalie -c` and run
  it on the target platform without installing Ruby or Natalie there.
- **Faster in certain cases.** Natalie has true parallel execution with OS threads,
  so CPU-intensive multi-threaded programs run faster than MRI with JIT. Also, a
  compiled program starts faster, so Natalie can make zippy little CLI programs.

## Limitations

Being AOT compiled necessitates certain concessions.

- **Runtime evaluation.** `eval` and friends is unavailable, except for a static
  string, or when you run your program with the `natalie` CLI directly, since the
  compiler must be available to compile the new source.
- **Loading Ruby files.** Natalie resolves `require`, `require_relative`, and `load`
  paths at compile time. Programs cannot build a list of files to load at runtime.
- **Gem compatibility.** Some gems need changes to run on Natalie, and we supply
  patches for common gems.

## Building

Natalie is tested on macOS and Ubuntu Linux. Windows is not yet supported.

Install [Nix](https://nixos.org/download/), then enter the development shell (or let
[direnv](https://direnv.net/) enter it for you) and build the release compiler. The
initial build uses MRI. Once bootstrapped, Natalie can compile and run Ruby programs
on its own.

```sh
nix develop
rake
```

### Installation

This builds and installs Natalie to the specified prefix:

```sh
nix develop -c rake install PREFIX="$HOME/opt/natalie"
```

Specify `BINDIR=some/path` if you want the binaries linked somewhere in addition to `$PREFIX/bin`.

LLVM is statically linked into the installed Natalie compiler. You still need a system C toolchain
to compile programs, e.g. `build-essential` on Ubuntu, Xcode Command Line Tools on macOS.

## Usage

**REPL:**

```sh
bin/natalie
```

**Run a Ruby script:**

```sh
bin/natalie examples/hello.rb
```

**Compile a file to an executable:**

```sh
bin/natalie -c hello examples/hello.rb
./hello
```

By default, `-c` embeds the Natalie runtime but uses dynamic linking for most libraries.
Use `--static-nolibc` on Linux or macOS to link third-party libraries statically while keeping system libraries dynamic.
Use `--static` (Linux only) to build a fully static binary.

```sh
bin/natalie --static-nolibc -c hello examples/hello.rb
```

**Install a gem into the `.gem` directory:**

```sh
bin/gem install rack --no-document
bin/natalie -e 'require "rack"; puts Rack.release'
```

## Running Tests

Natalie runs ruby/spec and its own spec-style tests with MSpec. Initialize
`ext/mspec` with `git submodule update --init ext/mspec` if it is missing.
To run a single spec:

```sh
bin/natalie -Itest/support -rspec spec/core/string/strip_spec.rb
```

This will run the tests and tell you if there are any failures.

Run the expected-passing suite with the release self-hosted compiler.

```sh
rake test
```

If you need to run a handful of tests locally, you can use the `test/runner.rb`
helper script:

```sh
bin/natalie test/runner.rb test/natalie/if_test.rb test/natalie/loop_test.rb
```

### What's the difference between the 'spec/' and 'test/' directories?

The files in `spec/` come from the excellent
[ruby/spec](https://github.com/ruby/spec) project, which is a community-curated repo
of test files that any Ruby implementation can use to compare its conformance to what
MRI (Matz's Ruby Interpreter) does. We copy specs over as we implement the part of
the language that they cover.

Everything in `test/` is stuff we wrote while working on Natalie. These are tests
that helped us bootstrap certain parts of the language and/or weren't covered as much
as we would like by the official Ruby specs. We use this to supplement the specs in
`spec/`.

## Copyright & License

Natalie is copyright 2025, Tim Morgan and contributors. Natalie is licensed under the
MIT License; see the `LICENSE` file in this directory for the full text.

Some parts of this program are copied from other sources, and the copyright belongs
to the respective owner. Such copyright notices are either at the top of the
respective file, in the same directory with a name like `LICENSE`, or both.

| file(s)                | copyright                         | license           |
| ---------------------- | --------------------------------- | ----------------- |
| `abbrev.rb`            | Akinori Musha                     | BSD               |
| `benchmark.rb`         | Gotoken                           | BSD               |
| `bigint.{h,c}`         | 983                               | Unlicense         |
| `cgi.rb`/`cgi/*`       | Wakou Aoyama                      | BSD               |
| `crypt.{h,c}`          | The Regents of the Univ. of Cali. | BSD               |
| `delegate.rb`          | Yukihiro Matsumoto                | BSD               |
| `dtoa.c`               | David M. Gay, Lucent Technologies | custom permissive |
| `ext/erb`              | Masatoshi SEKI and Takashi Kokubun | Ruby or BSD-2-Clause |
| `ipaddr.rb`            | Hajimu Umemoto and Akinori Musha  | BSD               |
| `ext/json`             | Florian Frank and contributors    | Ruby or BSD       |
| `ext/rubygems`         | Chad Fowler, Rich Kilmer, Jim Weirich, and contributors | RubyGems license / MIT |
| `ext/strscan`          | Minero Aoki and contributors      | Ruby or BSD       |
| `find.rb`              | Kazuki Tsujimoto                  | BSD               |
| `formatter.rb`         | Yukihiro Matsumoto                | BSD               |
| `linenoise`            | S. Sanfilippo and P. Noordhuis    | BSD               |
| `matrix.rb`/`matrix/*` | Marc-Andre Lafortune              | BSD               |
| `minicoro.h`           | Eduardo Bart                      | MIT               |
| `net/ftp.rb`           | Shugo Maeda                       | BSD               |
| `net/http*`/`net/protocol.rb` | Yukihiro Matsumoto and Minero Aoki | BSD       |
| `pp.rb`                | Yukihiro Matsumoto                | BSD               |
| `prettyprint.rb`       | Yukihiro Matsumoto                | BSD               |
| `resolv.rb`            | Tanaka Akira                      | BSD               |
| `shellwords.rb`        | Akinori MUSHA                     | BSD               |
| `spec/*`               | Engine Yard, Inc.                 | MIT               |
| `timeout.rb`           | Yukihiro Matsumoto                | BSD               |
| `unicode_normalize/*`  | Ayumu Nojima and Martin J. Dürst  | BSD               |
| `uri.rb`/`uri/*`       | Akira Yamada                      | BSD               |
| `version.rb`           | Engine Yard, Inc.                 | MIT               |
| `zlib`                 | Jean-loup Gailly and Mark Adler   | zlib license      |

See each file above for full copyright and license text.
