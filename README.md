# Natalie

[![GitHub build status](https://github.com/natalie-lang/natalie/actions/workflows/test.yml/badge.svg)](https://github.com/natalie-lang/natalie/actions?query=workflow%3ATest+branch%3Amaster)
[![MIT License](https://img.shields.io/badge/license-MIT-blue)](https://github.com/natalie-lang/natalie/blob/master/LICENSE)
[![justforfunnoreally.dev badge](https://img.shields.io/badge/justforfunnoreally-dev-9ff)](https://justforfunnoreally.dev)

Natalie is a work-in-progress Ruby implementation.

It provides an ahead-of-time compiler, written in Ruby, using LLVM with a Rust runtime.
Also, the language has a REPL that performs incremental compilation.

![demo screencast](examples/demo.gif)

There is much work left to do before this is useful. Please let me know if you
want to help!

## Building

Natalie is tested on macOS and Ubuntu Linux. Windows is not yet supported.

Install [Nix](https://nixos.org/download/), then enter the development shell
(or let [direnv](https://direnv.net/) enter it for you) and bootstrap the
release compiler.

```sh
nix develop
bundle install
bundle exec rake build_release bootstrap
```

MRI runs the initial build and produces the self-hosted compiler at `bin/nat`.
Use `bin/nat` for everyday development and rerun the build after changing the
compiler or runtime. Use `bin/natalie` to run the compiler directly under MRI
when diagnosing a bootstrap problem.

## Usage

**REPL:**

```sh
bin/nat
```

**Run a Ruby script:**

```sh
bin/nat examples/hello.rb
```

**Compile a file to an executable:**

```sh
bin/nat -c hello examples/hello.rb
./hello
```

## Running Tests

Natalie runs ruby/spec and its own spec-style tests with MSpec. Initialize
`ext/mspec` with `git submodule update --init ext/mspec` if it is missing.
To run a single spec:

```sh
NAT_BINARY=bin/nat bin/nat -Itest/support -rspec spec/core/string/strip_spec.rb
```

This will run the tests and tell you if there are any failures.

Run the expected-passing suite with the release self-hosted compiler.

```sh
bundle exec rake build_release test
```

The test task bootstraps `bin/nat` as needed. Set `NAT_BINARY=bin/natalie`
when you want to run the same tests with the MRI-hosted compiler.

Lastly, if you need to run a handful of tests locally, you can use the
`test/runner.rb` helper script:

```sh
NAT_BINARY=bin/nat bin/nat test/runner.rb test/natalie/if_test.rb test/natalie/loop_test.rb
```

### What's the difference between the 'spec/' and 'test/' directories?

The files in `spec/` come from the excellent [ruby/spec](https://github.com/ruby/spec)
project, which is a community-curated repo of test files that any Ruby
implementation can use to compare its conformance to what MRI (Matz's Ruby
Interpreter) does. We copy specs over as we implement the part of the language
that they cover.

Everything in `test/` is stuff we wrote while working on Natalie. These are
tests that helped us bootstrap certain parts of the language and/or weren't
covered as much as we would like by the official Ruby specs. We use this
to supplement the specs in `spec/`.

## Copyright & License

Natalie is copyright 2025, Tim Morgan and contributors. Natalie is licensed
under the MIT License; see the `LICENSE` file in this directory for the full text.

Some parts of this program are copied from other sources, and the copyright
belongs to the respective owner. Such copyright notices are either at the top of
the respective file, in the same directory with a name like `LICENSE`, or both.

| file(s)                | copyright                         | license           |
| ---------------------- | --------------------------------- | ----------------- |
| `abbrev.rb`            | Akinori Musha                     | BSD               |
| `benchmark.rb`         | Gotoken                           | BSD               |
| `bigint.{h,c}`         | 983                               | Unlicense         |
| `cgi.rb`/`cgi/*`       | Wakou Aoyama                      | BSD               |
| `crypt.{h,c}`          | The Regents of the Univ. of Cali. | BSD               |
| `delegate.rb`          | Yukihiro Matsumoto                | BSD               |
| `dtoa.c`               | David M. Gay, Lucent Technologies | custom permissive |
| `erb/util.rb`          | Masatoshi SEKI                    | BSD               |
| `ipaddr.rb`            | Hajimu Umemoto and Akinori Musha  | BSD               |
| `ext/json`             | Florian Frank and contributors    | Ruby or BSD       |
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
