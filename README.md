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
(or let [direnv](https://direnv.net/) enter it for you) and build the
release compiler. The bootstrap uses the gems shipped with Ruby 4.0.

```sh
nix develop
rake
```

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

Running a script with `bin/natalie` enables runtime string evaluation for
`eval`, `Binding#eval`, `class_eval`, `module_eval`, and `instance_eval`.
On a cache miss, the program starts a compiler process to build a shared
library in a private temporary directory. The program runs
the code against its own live Ruby objects. The launcher removes the directory
when the program exits.

Executables built with `-c` can read and write binding locals and use these
methods with a single string literal. A literal `scope.eval("x + 1")` resolves
`x` against the actual binding without starting the compiler. The compiler
rejects bare `eval` calls with dynamic source or an explicit binding, including
in dependencies compiled from source. Indirect calls and dynamic strings
passed to the receiver-based methods raise `TypeError` at runtime.

**Install a gem into the `.gem` directory:**

```sh
bin/gem install rack --no-document
bin/natalie -e 'require "rack"; puts Rack.release'
```

`bin/gem install` automatically tries to prepare reusable objects for the
Ruby files reachable from a pure-Ruby gem's main require. Natalie puts these
objects under `GEM_HOME/natalie/<target>/<abi>/<gem-full-name>/`. App builds
still resolve the Ruby source and use matching objects to skip LLVM code
generation. If precompilation fails, the gem remains installed and Natalie
can try to compile it from source during an app build.

After a successful precompile, Natalie keeps the current ABI and the most
recently written previous ABI for that target. You can delete the
`natalie/` directory to reclaim the cache space.

For source gems that build a C extension with `extconf.rb` and `mkmf`,
`bin/gem install` selects the source package and builds against Natalie's Ruby
C API headers. Installed native archives live under `GEM_HOME/extensions/`
and link into the app at compile time. An extension needs support for every
Ruby C API it calls.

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

On a fresh checkout, Rake builds stage 1, installs the gems in
`test/Gemfile` with Natalie's Bundler, and runs Minitest under Natalie.
It also builds native test fixtures and runs the Onigmo checks. To repeat
the Ruby suite after setup, run `bin/natalie test/all.rb`.

Rake keeps stage 2 selected if you built it. Set `NAT_BINARY=exe/natalie`
to exercise the MRI-hosted compiler. MRI also provides reference output
for comparison tests. Outside Nix, install the MRI `ffi` gem for those tests.

Lastly, if you need to run a handful of tests locally, you can use the
`test/runner.rb` helper script:

```sh
bin/natalie test/runner.rb test/natalie/if_test.rb test/natalie/loop_test.rb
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
