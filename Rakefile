require_relative 'lib/natalie/host_gems'
require_relative './lib/natalie/compiler/flags'
require_relative './lib/natalie/bundled_gems'
require 'digest'
require 'shellwords'
require 'tmpdir'
HEADERS = Rake::FileList['include/**/*.h'] + ['build/onigmo/include/onigmo.h']

task default: :build

DEFAULT_BUILD_MODE = 'release'.freeze
MRI_COMPILER = 'exe/natalie'.freeze
# MRI builds the tools and stage 1 together. The cache isolates each entry
# point but shares required Ruby units with identical IR and target settings.
BOOTSTRAP_CACHE = 'build/stage1/cache'.freeze
STAGE1_COMPILER = 'build/stage1/bin/natalie'.freeze
STAGE2_COMPILER = 'build/stage2/bin/natalie'.freeze
DEFAULT_COMPILER = 'bin/natalie'.freeze
GEM_CLI = 'build/natalie-gem'.freeze
BUNDLE_CLI = 'build/natalie-bundle'.freeze
DL_EXT = RbConfig::CONFIG['DLEXT']
SO_EXT = RbConfig::CONFIG['SOEXT']
SRC_DIRECTORIES = Dir.new('src').children.select { |p| File.directory?(File.join('src', p)) }

desc 'Build and select the stage 1 compiler (default)'
task build: :stage1

desc 'Build the runtime and supporting tools for the current build mode'
task :build_runtime do
  type = current_build_mode
  Rake::Task["build_#{type}"].invoke
end

desc 'Build Natalie with release optimizations enabled and warnings off (default)'
task build_release: %i[set_build_release libnatalie prism_c_ext libnat gem_resolver] do
  puts 'Build mode: release'
end

desc 'Build Natalie with no optimization and all warnings'
task build_debug: %i[set_build_debug libnatalie prism_c_ext libnat gem_resolver ctags] do
  puts 'Build mode: debug'
end

desc 'Build Natalie with sanitizers enabled'
task build_sanitized: %i[set_build_sanitized libnatalie prism_c_ext libnat gem_resolver] do
  puts 'Build mode: sanitized'
end

desc 'Remove temporary files created during build'
task :clean do
  SRC_DIRECTORIES.each do |subdir|
    path = File.join('build', subdir)
    rm_rf path
  end
  rm_rf 'build/build.log'
  rm_rf 'build/generated'
  rm_rf 'build/libnatalie_base.a'
  rm_rf 'build/libnatalie_rust_support.a'
  rm_rf "build/libnatalie_base.#{SO_EXT}"
  rm_rf BOOTSTRAP_CACHE
  rm_rf 'build/stdlib'
  rm_rf 'build/rubygems'
  rm_rf 'build/rubygems-cache'
  rm_rf 'build/natalie-gem-resolve'
  rm_rf "build/libnat.#{SO_EXT}"
  rm_rf Rake::FileList['build/*.o']
  rm_rf 'test/build'
end

desc 'Remove all generated files'
task :clobber do
  rm_rf 'build'
  rm_f DEFAULT_COMPILER
  rm_rf '.build'
  rm_rf 'test/build'
end

task distclean: :clobber

task test_gems: :build_test_compiler do
  Rake::Task[:stage1].invoke unless File.executable?(DEFAULT_COMPILER)
  Dir.chdir('test') { sh '../bin/bundle', 'install' }
end

desc 'Run the test suite'
task test: %i[test_gems build_test_support test_onigmo] do
  sh({ 'NAT_BINARY' => test_compiler }, DEFAULT_COMPILER, 'test/all.rb')
end

desc 'Test the vendored Onigmo library'
task test_onigmo: 'build/onigmo/lib/libonigmo.a' do
  mkdir_p 'test/build'
  sh(
    *Shellwords.split(cc),
    '-std=gnu17',
    '-Iext/onigmo',
    'test/onigmo/case_map_test.c',
    'build/onigmo/lib/libonigmo.a',
    '-o',
    'test/build/onigmo_case_map_test',
  )
  sh 'test/build/onigmo_case_map_test'
end

desc 'Run the most-recently-modified test'
task test_last_modified: :build_test_compiler do
  last_edited = Dir['test/**/*_test.rb', 'spec/**/*_spec.rb'].max_by { |path| File.stat(path).mtime.to_i }
  sh(
    { 'NAT_BINARY' => test_compiler },
    test_compiler,
    '-I',
    'test/support',
    '-rspec',
    *Shellwords.split(ENV.fetch('FLAGS', '')),
    last_edited,
  )
end

desc 'Run a folder with tests'
task :test_folder, [:folder] => :build_test_compiler do |task, args|
  if args[:folder].nil?
    warn("Please run with the folder as argument: `rake #{task.name}[<spec/X/Y>]")
    exit(1)
  elsif !File.directory?(args[:folder])
    warn("The folder #{args[:folder]} does not exist or is not a directory")
    exit(1)
  else
    specs = Dir["#{args[:folder]}/**/*_test.rb", "#{args[:folder]}/**/*_spec.rb"]
    sh({ 'NAT_BINARY' => test_compiler }, test_compiler, 'test/runner.rb', *specs)
  end
end

desc 'Run the most-recently-modified test when any source files change (requires entr binary)'
task :watch do
  sh 'find . \( -path build -o -path ext -o -path master \) -prune ' \
       "-o -name '*.rs' -o -name '*.c' -o -name '*.h' -o -name '*.rb' | " \
       "entr -c -s 'rake test_last_modified'"
end

# The self-hosted compiler is a bit slow yet, so let's run a core subset
# of the tests during regular CI.
desc 'Test that the self-hosted compiler builds and runs a core subset of the tests'
task test_self_hosted: %i[stage1 test_gems build_test_support] do
  sh DEFAULT_COMPILER, '--version'
  env = { 'NAT_BINARY' => DEFAULT_COMPILER, 'GLOB' => 'spec/language/*_spec.rb', 'SPEC_TIMEOUT' => '480' }
  sh env, DEFAULT_COMPILER, 'test/all.rb'
end

desc 'Test that the self-hosted compiler builds and runs the full test suite'
task test_self_hosted_full: %i[test_gems build_test_support] do
  sh test_compiler, '--version'
  env = { 'NAT_BINARY' => test_compiler }
  sh env, DEFAULT_COMPILER, 'test/all.rb'
end

desc 'Test that some representative code runs with the AddressSanitizer enabled'
task test_asan: :build_sanitized do
  ENV['ASAN_OPTIONS'] ||= 'detect_stack_use_after_return=1'
  sh 'ruby test/asan_test.rb'
end

desc 'Check LLVM AddressSanitizer instrumentation and fiber stack scanning'
task test_asan_smoke: %i[set_build_sanitized libnatalie prism_c_ext] do
  ENV['ASAN_OPTIONS'] ||= 'detect_stack_use_after_return=1'
  sh 'ruby test/asan_smoke_test.rb'
end

task test_all_ruby_spec_nightly: :build_test_compiler do
  unless ENV['CI']
    puts 'This task only runs on CI because it replaces the spec directory.'
    puts 'Please set CI=true if you really want to run this.'
    exit 1
  end

  sh <<~END
    set -e
    gem install concurrent-ruby --no-document
    git clone https://github.com/ruby/spec /tmp/ruby_spec
    if [ -n "$RUBY_SPEC_SHA" ]; then git -C /tmp/ruby_spec checkout --detach "$RUBY_SPEC_SHA"; fi
    mv spec/support spec/spec_helper.rb /tmp/ruby_spec
    rm -rf spec
    mv /tmp/ruby_spec spec
  END

  sh({ 'NAT_BINARY' => test_compiler }, 'ruby spec/support/nightly_ruby_spec_runner.rb')
  sh 'ruby spec/support/nightly_ruby_spec_report.rb nightly-0.json' unless ENV['SHARD_COUNT']
end

task test_perf: %i[build_release build_test_compiler] do
  sh 'ruby spec/support/test_perf.rb'
end

task test_perf_quickly: %i[build_release build_test_compiler] do
  sh 'ruby spec/support/test_perf.rb --quickly'
end

task output_language_specs: %w[update_submodules prism_c_ext build/generated/numbers.rb] do
  version = RUBY_VERSION.sub(/\.\d+$/, '')
  mkdir_p "output/ruby#{version}"
  sh "GLOB=spec/language/**/*_spec.rb ruby tools/compiler_output_specs.rb output/ruby#{version}"
end

desc 'Build the stage 1 compiler under MRI and select it at bin/natalie'
task stage1: [:build_runtime, STAGE1_COMPILER] do
  select_compiler(STAGE1_COMPILER)
  Rake::Task[:rubygems_cache].invoke
end

desc 'Build the stage 2 compiler with stage 1 and select it at bin/natalie'
task stage2: [:build_runtime, STAGE2_COMPILER] do
  select_compiler(STAGE2_COMPILER)
  Rake::Task[:rubygems_cache].invoke
end

task bootstrap: :stage1

desc 'Install Natalie under PREFIX and optionally link commands into BINDIR'
task :install, %i[prefix bindir] do |_, args|
  prefix = args[:prefix] || ENV['PREFIX']
  if prefix.nil? || prefix.empty?
    abort "Supply an installation prefix with rake 'install[/path]' or rake install PREFIX=/path."
  end

  require_relative 'tools/package_natalie'
  prefix = File.expand_path(prefix)
  bindir = args[:bindir] || ENV['BINDIR']
  bindir = nil if bindir == ''
  bindir = File.expand_path(bindir) if bindir
  InstallNatalie.check(prefix, bindir:)
  Rake::Task[:build_release].invoke
  Rake::Task[STAGE1_COMPILER].invoke
  Rake::Task[GEM_CLI].invoke
  Rake::Task[BUNDLE_CLI].invoke
  Rake::Task[:rubygems_cache].invoke
  PackageNatalie.install(prefix, package_images, bindir:)
  puts "Installed Natalie in #{prefix}"
  puts "Linked Natalie commands in #{bindir}" if bindir && !File.identical?(bindir, File.join(prefix, 'bin'))
end

desc 'Build a binary release tarball, optionally setting OUTPUT'
task package: [:build_release, STAGE1_COMPILER, GEM_CLI, BUNDLE_CLI, :rubygems_cache] do
  require_relative 'tools/package_natalie'
  platform = RbConfig::CONFIG.fetch('host_os').start_with?('darwin') ? 'darwin' : 'linux'
  output =
    File.expand_path(ENV.fetch('OUTPUT') { "build/natalie-#{platform}-#{RbConfig::CONFIG.fetch('host_cpu')}.tar.gz" })
  PackageNatalie.create(output, package_images)
  puts "Packaged Natalie in #{output}"
end

def select_compiler(compiler)
  target = "../#{compiler}"
  return if File.symlink?(DEFAULT_COMPILER) && File.readlink(DEFAULT_COMPILER) == target

  mkdir_p File.dirname(DEFAULT_COMPILER)
  Dir.mktmpdir('natalie-', File.dirname(DEFAULT_COMPILER)) do |directory|
    link = File.join(directory, 'natalie')
    File.symlink(target, link)
    File.rename(link, DEFAULT_COMPILER)
  end
end

def test_compiler
  ENV.fetch('NAT_BINARY', DEFAULT_COMPILER)
end

task build_test_compiler: :build_runtime do
  if File.expand_path(test_compiler) == File.expand_path(DEFAULT_COMPILER)
    stage2_selected = File.symlink?(DEFAULT_COMPILER) && File.readlink(DEFAULT_COMPILER) == "../#{STAGE2_COMPILER}"
    Rake::Task[stage2_selected ? :stage2 : :stage1].invoke
  end
end

desc 'Build MRI C Extension for Prism'
task prism_c_ext: ["build/libprism.#{SO_EXT}", "build/prism/ext/prism/prism.#{DL_EXT}"]

desc 'Show line counts for the project'
task :cloc do
  sh 'cloc include lib src test'
end

desc 'Generate tags file for development'
task :ctags do
  if system('command -v ctags 2>&1 >/dev/null')
    out = `ctags #{HEADERS + SOURCES} 2>&1`
    puts out unless $?.success?
  else
    puts 'Note: ctags is not available on this system'
  end
end
task tags: :ctags

desc 'Format C code with clang-format, Rust with rustfmt, and Ruby with Syntax Tree'
task :format do
  sh 'find include src lib ' \
       "-type f \\( -name '*.c' -o -name '*.h' \\) " \
       '-exec clang-format -i --style=file {} +'
  # rustfmt follows `mod` declarations from the crate root, so this covers src/.
  sh 'rustfmt', 'src/runtime.rs', *Dir['lib/*.rs', 'test/support/**/*.rs']
  stree_files = FileList[%w[test/Gemfile Rakefile lib/**/*.rb test/**/*.rb exe/natalie examples/**/*.rb]]
  # stree reads its options and ignored files from .streerc. It runs outside
  # Bundler so the nix-provided copy finds its own gems.
  run_stree = -> { sh ENV.fetch('NAT_STREE', 'stree'), 'write', *stree_files }
  defined?(Bundler) ? Bundler.with_unbundled_env(&run_stree) : run_stree.call
end

desc 'Show TODO and FIXME comments in the project'
task :todo do
  sh "egrep -r 'FIXME|TODO' src include lib"
end

desc 'Run clang-tidy'
task tidy: %i[build_runtime tidy_internal]

# # # # Build Compile Database # # # #

if system('command -v compiledb 2>&1 >/dev/null')
  $compiledb_out = []

  def $stderr.puts(str)
    write(str + "\n")
    $compiledb_out << str
  end

  task :write_compile_database do
    if $compiledb_out.any?
      File.write('build/build.log', $compiledb_out.join("\n"))
      sh 'compiledb < build/build.log'
    end
  end
else
  task :write_compile_database do
    # noop
  end
end

# # # # Internal Tasks and Rules # # # #

file 'build/onigmo/include/onigmo.h' => 'build/onigmo/lib/libonigmo.a' do |t|
  mkdir_p File.dirname(t.name)
  cp 'ext/onigmo/onigmo.h', t.name
end

PRIMARY_SOURCES = Rake::FileList['src/**/*.c'].exclude('src/des_tables.c')
RUBY_SOURCES = Rake::FileList['src/**/*.rb']
LIBNAT_SOURCES = Rake::FileList['lib/natalie/**/*.rb', 'lib/libnat_api.rb', 'lib/natalie.rb']
STDLIB_LIB = 'build/stdlib/lib'.freeze
DEFAULT_GEM_SPEC_DIR = 'build/stdlib/specifications/default'.freeze
DEFAULT_GEM_SPECS = 'build/stdlib/default_specs.rb'.freeze
RUBYGEMS_PACKAGE = 'build/rubygems/lib/rubygems.rb'.freeze

def stage_default_library(source, relative_path = File.basename(source), prerequisites: nil)
  destination = File.join(STDLIB_LIB, relative_path)
  file destination => prerequisites || [source, *Dir.glob("#{source}/**/*")] do
    parent = File.dirname(destination)
    mkdir_p parent
    Dir.mktmpdir('stdlib-', parent) do |directory|
      staged = File.join(directory, File.basename(destination))
      cp_r source, staged
      rm_rf destination if File.directory?(destination)
      mv staged, destination
    end
  end
  destination
end

def stage_default_gem_package(
  name,
  source: "ext/#{name}",
  prerequisites: [],
  files: nil,
  patch: "#{source}-patches/natalie.patch"
)
  package = "build/stdlib/#{name}"
  file package => [
         'Rakefile',
         'ext',
         source,
         "#{source}/#{name}.gemspec",
         *Dir["#{source}/{lib,ext}/**/*", "#{source}-patches", patch],
         *prerequisites,
       ] do
    mkdir_p File.dirname(package)
    Dir.mktmpdir("#{name}-package-", File.dirname(package)) do |directory|
      staged = File.join(directory, name)
      mkdir_p staged
      entries = files ? files.map { |path| File.join(source, path) } : Dir.glob("#{source}/*")
      cp_r entries, staged
      mkdir_p File.join(staged, 'lib')
      sh 'patch', '-f', '-p1', '-d', staged, '-i', File.expand_path(patch) if File.file?(patch)
      yield staged, package if block_given?
      rm_rf package
      mv staged, package
    end
  end
  package
end

def stage_ruby_default_gem(name, library_entries)
  package = stage_default_gem_package(name, files: ['lib', "#{name}.gemspec"])
  library_entries.map { |entry| stage_default_library("#{package}/lib/#{entry}", entry, prerequisites: [package]) }
end

def stage_native_default_gem(name, library_entries, extensions:, patches:, headers: [], source: "ext/#{name}")
  prerequisites = [
    'exe/natalie-gem-extension.rb',
    'exe/natalie-gem-mkmf.rb',
    'ext/rubygems',
    *Dir['include/natalie/cext/**/*.h'],
    *patches.map { |path| "#{source}-patches/#{File.basename(path)}.patch" },
    *headers,
  ]
  package =
    stage_default_gem_package(name, source:, prerequisites:) do |staged, package|
      patches.each { |path| sh 'patch', File.join(staged, path), "#{source}-patches/#{File.basename(path)}.patch" }

      args = []
      # mkmf probes do not link the Natalie runtime that provides rb_reg_onig_match.
      args << '--with-cppflags=-DHAVE_RB_REG_ONIG_MATCH' if name == 'strscan'
      if name == 'openssl'
        require_relative 'lib/natalie/compiler/native_build/pkg_config'
        pkg_config = Natalie::Compiler::NativeBuild::PkgConfig
        pkg_config.query(pkg_config::OPENSSL, '--exists')
        %w[include lib].each do |directory|
          path = pkg_config.query('openssl', "--variable=#{directory}dir", split: false)
          args << "--with-openssl-#{directory}=#{path}"
        end
      end
      includes = headers.map { |path| File.expand_path(File.dirname(path)) }.uniq
      args << "--with-opt-include=#{includes.join(File::PATH_SEPARATOR)}" unless includes.empty?
      args << "--with-cflags=#{RbConfig::CONFIG.fetch('CFLAGS')} #{c_sanitizer_flags}" unless c_sanitizer_flags.empty?
      extensions.each do |extension, dependencies|
        sh(
          { 'RUBYOPT' => nil, 'RUBYLIB' => nil, 'BUNDLER_SETUP' => nil, 'NAT_GEM_BUILD_ARGS' => args.shelljoin },
          RbConfig.ruby,
          '--disable-gems',
          '-Iext/rubygems/lib',
          'exe/natalie-gem-extension.rb',
          File.join(staged, extension),
          File.join(staged, 'lib'),
          "default-gem/#{extension.delete_prefix('ext/')}",
          File.join(package, extension),
          *dependencies,
        )
      end
    end
  library_entries.map { |entry| stage_default_library("#{package}/lib/#{entry}", entry, prerequisites: [package]) }
end

def stage_bundler
  source = 'ext/rubygems'
  package =
    stage_default_gem_package(
      'bundler',
      source:,
      files: %w[bundler.gemspec exe lib MIT.txt],
      patch: 'ext/bundler-patches/natalie.patch',
      prerequisites: Dir["#{source}/exe/*"],
    ) do |staged|
      # Loading Bundler's version in Rake would overwrite the host Bundler's constants.
      command = [
        RbConfig.ruby,
        '--disable-gems',
        '-rrubygems',
        '-e',
        "print Gem::Specification.load('bundler.gemspec').to_ruby",
      ]
      spec = IO.popen({ 'RUBYOPT' => nil, 'RUBYLIB' => nil }, command, chdir: staged, &:read)
      raise 'Could not load the Bundler gemspec' unless $?.success?
      File.write(File.join(staged, 'bundler.gemspec'), spec)
    end
  %w[bundler.rb bundler].map do |entry|
    stage_default_library("#{package}/lib/#{entry}", entry, prerequisites: [package])
  end
end

DEFAULT_GEMS = {
  'bundler' => stage_bundler,
  'date' =>
    stage_native_default_gem(
      'date',
      %w[date.rb date_core.natext date_core.a],
      extensions: {
        'ext/date' => [],
      },
      patches: [],
      headers: %w[build/onigmo/include/onigmo.h],
    ),
  'digest' =>
    stage_native_default_gem(
      'digest',
      %w[digest.rb digest digest.natext digest.a],
      extensions: {
        'ext/digest' => [],
        'ext/digest/md5' => ['digest'],
        'ext/digest/sha1' => ['digest'],
        'ext/digest/sha2' => ['digest'],
        'ext/digest/rmd160' => ['digest'],
        'ext/digest/bubblebabble' => ['digest'],
      },
      patches: [],
    ),
  'etc' =>
    stage_native_default_gem('etc', %w[etc.natext etc.a], extensions: { 'ext/etc' => ['rbconfig'] }, patches: []),
  'fcntl' =>
    stage_native_default_gem('fcntl', %w[fcntl.natext fcntl.a], extensions: { 'ext/fcntl' => [] }, patches: []),
  'io-console' =>
    stage_native_default_gem(
      'io-console',
      %w[io/console.natext io/console.a io/console/size.rb],
      extensions: {
        'ext/io/console' => [],
      },
      patches: [],
    ),
  'io-nonblock' =>
    stage_native_default_gem(
      'io-nonblock',
      %w[io/nonblock.natext io/nonblock.a],
      extensions: {
        'ext/io/nonblock' => [],
      },
      patches: %w[ext/io/nonblock/nonblock.c],
    ),
  'io-wait' =>
    stage_native_default_gem('io-wait', %w[io/wait.natext io/wait.a], extensions: { 'ext/io/wait' => [] }, patches: []),
  'json' =>
    stage_native_default_gem(
      'json',
      %w[json.rb json],
      extensions: {
        'ext/json/ext/parser' => %w[json/common],
        'ext/json/ext/generator' => %w[json/common json/ext/generator/state],
      },
      patches: [],
    ),
  'openssl' =>
    stage_native_default_gem(
      'openssl',
      %w[openssl.rb openssl openssl.natext openssl.a],
      extensions: {
        'ext/openssl' => %w[digest],
      },
      patches: [],
    ),
  'psych' =>
    stage_native_default_gem(
      'psych',
      %w[psych.rb psych psych.natext psych.a],
      extensions: {
        'ext/psych' => %w[psych/syntax_error],
      },
      patches: [],
    ),
  'strscan' =>
    stage_native_default_gem(
      'strscan',
      %w[strscan.rb strscan/strscan.rb strscan.natext strscan.a],
      extensions: {
        'ext/strscan' => [],
      },
      patches: [],
      headers: %w[build/onigmo/include/onigmo.h],
    ),
  'zlib' =>
    stage_native_default_gem(
      'zlib',
      %w[zlib.natext zlib.a],
      extensions: {
        'ext/zlib' => [],
      },
      patches: [],
      source: 'ext/ruby-zlib',
    ),
}.merge(
  {
    'net-http' => %w[net/http net/http.rb net/https.rb],
    'net-protocol' => %w[net/protocol.rb],
    'English' => %w[English.rb],
    'delegate' => %w[delegate.rb],
    'did_you_mean' => %w[did_you_mean did_you_mean.rb],
    'erb' => %w[erb erb.rb],
    'fileutils' => %w[fileutils.rb],
    'find' => %w[find.rb],
    'forwardable' => %w[forwardable.rb],
    'ipaddr' => %w[ipaddr.rb],
    'open-uri' => %w[open-uri.rb],
    'open3' => %w[open3.rb open3/version.rb],
    'optparse' => %w[optionparser.rb optparse optparse.rb],
    'pp' => %w[pp.rb],
    'prettyprint' => %w[prettyprint.rb],
    'resolv' => %w[resolv.rb],
    'ruby2_keywords' => %w[ruby2_keywords.rb],
    'securerandom' => %w[securerandom.rb],
    'shellwords' => %w[shellwords.rb],
    'singleton' => %w[singleton.rb],
    'stringio' => %w[stringio.rb],
    'timeout' => %w[timeout.rb],
    'tempfile' => %w[tempfile.rb],
    'time' => %w[time.rb],
    'tmpdir' => %w[tmpdir.rb],
    'un' => %w[un.rb],
    'uri' => %w[uri uri.rb],
    'yaml' => %w[yaml.rb yaml],
  }.to_h { |name, entries| [name, stage_ruby_default_gem(name, entries)] },
).freeze
DEFAULT_GEM_ARTIFACTS = DEFAULT_GEMS.values.flatten.freeze

# Clear native artifacts left by builds that used the StringIO C extension.
file 'build/stdlib/stringio' do
  rm_f %W[#{STDLIB_LIB}/stringio.natext #{STDLIB_LIB}/stringio.a]
end

def fetch_bundled_gem(archive, checksum)
  return if File.file?(archive) && Digest::SHA256.file(archive).hexdigest == checksum

  require 'rubygems/remote_fetcher'
  filename = File.basename(archive)
  puts "Downloading #{filename}"
  contents = Gem::RemoteFetcher.fetcher.fetch_path("https://rubygems.org/downloads/#{filename}")
  raise "SHA-256 mismatch for #{filename}" unless Digest::SHA256.hexdigest(contents) == checksum

  cache = File.dirname(archive)
  mkdir_p cache
  Dir.mktmpdir('download-', cache) do |directory|
    downloaded = File.join(directory, filename)
    File.binwrite(downloaded, contents)
    mv downloaded, archive
  end
end

BUNDLED_GEM_INSTALLATIONS =
  File
    .foreach('ext/bundled-gems/manifest')
    .filter_map do |line|
      name, version, checksum, kind = line.sub(/#.*/, '').split
      next unless name

      full_name = "#{name}-#{version}"
      archive = File.join(Natalie::BundledGems::DIR, 'cache', "#{full_name}.gem")
      receipt = File.join(Natalie::BundledGems::DIR, '.installed', full_name)
      patch = File.expand_path("ext/bundled-gems/#{full_name}.patch")
      patch = nil unless File.file?(patch)
      inputs = [patch].compact
      if kind == 'native'
        inputs.concat(['exe/natalie-gem-extension.rb', 'exe/natalie-gem-mkmf.rb', *Dir['include/natalie/cext/**/*.h']])
      end
      file receipt => inputs do
        require 'rubygems/installer'
        fetch_bundled_gem(archive, checksum)
        # Resolve dependencies at activation against Natalie's bundled and default gems.
        installer = Gem::Installer.at(archive, install_dir: Natalie::BundledGems::DIR, ignore_dependencies: true)
        if kind == 'native'
          # Install the gem with bootstrap Ruby and build its extensions for Natalie.
          build_extension = method(:sh)
          builder = File.expand_path('exe/natalie-gem-extension.rb')
          rubygems = File.expand_path('ext/rubygems/lib')
          installer.define_singleton_method(:build_extensions) do
            destination = File.join(spec.base_dir, 'extensions', Gem::Platform.local.to_s, 'natalie-1', spec.full_name)
            FileUtils.mkdir_p(destination)
            spec.extensions.each do |extension|
              directory = File.expand_path(File.dirname(extension), gem_dir)
              build_extension.call(
                { 'RUBYOPT' => nil, 'RUBYLIB' => nil, 'BUNDLER_SETUP' => nil, 'NAT_GEM_BUILD_ARGS' => nil },
                RbConfig.ruby,
                '--disable-gems',
                "-I#{rubygems}",
                builder,
                directory,
                destination,
                "#{spec.full_name}/#{extension}",
                directory,
              )
            end
            FileUtils.touch(File.join(destination, 'gem.build_complete'))
          end
        end
        if patch
          # Check the patch before RubyGems replaces any existing installation.
          Dir.mktmpdir('bundled-gem-') do |directory|
            package = installer.package
            package.extract_files(directory)
            sh 'patch', '-d', directory, '-p1', '-i', patch
            package.define_singleton_method(:extract_files) do |destination|
              entries = Dir.children(directory).map { |entry| File.join(directory, entry) }
              FileUtils.cp_r(entries, destination, preserve: true)
            end
            installer.install
          end
        else
          installer.install
        end
        # Keep the receipt after an uninstall so a routine build respects it.
        mkdir_p File.dirname(receipt)
        touch receipt
      end
      receipt
    end
    .freeze

desc 'Install the gems bundled with Natalie'
task bundled_gems: BUNDLED_GEM_INSTALLATIONS

SPECIAL_SOURCES = Rake::FileList['build/generated/platform.c']
SOURCES = PRIMARY_SOURCES + RUBY_SOURCES + LIBNAT_SOURCES + SPECIAL_SOURCES

PRIMARY_OBJECT_FILES = PRIMARY_SOURCES.sub('src/', 'build/').pathmap('%p.o')
RUBY_OBJECT_FILES = RUBY_SOURCES.pathmap('build/generated/%{^src/,}p.o')
SPECIAL_OBJECT_FILES = SPECIAL_SOURCES.pathmap('%p.o')
OBJECT_FILES = PRIMARY_OBJECT_FILES + RUBY_OBJECT_FILES + SPECIAL_OBJECT_FILES + %w[build/runtime.rs.o]

# Rust extensions (`require 'name.rs'`) compile against this metadata.
RUNTIME_METADATA = 'build/libnatalie_runtime.rmeta'

file 'build/runtime.rs.o' => %w[
       src/runtime.rs
       src/bindings_support.rs
       src/allocation.rs
       src/args.rs
       src/array_packer.rs
       src/array_object.rs
       src/array_storage.rs
       src/backtrace.rs
       src/block.rs
       src/bootstrap.rs
       src/finalizer.rs
       src/byte_buffer.rs
       src/bsearch.rs
       src/c_extension.rs
       src/class_object.rs
       src/class_variables.rs
       src/complex_object.rs
       src/constant.rs
       src/dir_object.rs
       src/encoding.rs
       src/encoding/cjk_tables.rs
       src/encoding/gb18030.rs
       src/encoding/gb18030_tables.rs
       src/encoding/multibyte.rs
       src/encoding/single_byte.rs
       src/encoding/transcode.rs
       src/env.rs
       src/env/binding.rs
       src/env_object.rs
       src/enumerator/arithmetic_sequence_object.rs
       src/float_object.rs
       src/global_env.rs
       src/global_env/loaded_files.rs
       src/global_variable_info.rs
       src/global_variable_info/read_hooks.rs
       src/global_variable_info/write_hooks.rs
       src/exception_object.rs
       src/file_object.rs
       src/gc.rs
       src/hash_object.rs
       src/iclass_object.rs
       src/instance_variables.rs
       src/io_buffer_object.rs
       src/io_object.rs
       src/ioutil.rs
       src/integer_methods.rs
       src/kernel_module.rs
       src/lexical_scope.rs
       src/llvm_runtime.rs
       src/match_data_object.rs
       src/once_cache.rs
       src/method.rs
       src/method_object.rs
       src/module_object.rs
       src/module_object/refinement.rs
       src/object.rs
       src/proc_object.rs
       src/process_module.rs
       src/range_object.rs
       src/random_object.rs
       src/rust_call.rs
       src/rust_method.rs
       src/sys.rs
       src/rational_object.rs
       src/regexp_object.rs
       src/signal_module.rs
       src/string_buffer.rs
       src/string_object.rs
       src/string_unpacker.rs
       src/stringio.rs
       src/symbol_object.rs
       src/throw_catch_exception.rs
       src/time_object.rs
       src/top_level.rs
       src/thread_object.rs
       src/thread/queue.rs
       src/thread/backtrace/location_object.rs
       src/value.rs
       src/weak_map.rs
       .build
       Rakefile
       build/generated/bindings.rs
       build/generated/builtin_files.rs
     ] do |t|
  mkdir_p File.dirname(t.name)
  flags = current_build_mode == 'release' ? %w[-C opt-level=3] : %w[-C debuginfo=2]
  sh(
    ENV.fetch('RUSTC', 'rustc'),
    '--edition=2021',
    '--crate-type=lib',
    '--crate-name=natalie_runtime',
    "--emit=obj=#{t.name},metadata=#{RUNTIME_METADATA}",
    '-C',
    'panic=abort',
    '-C',
    'relocation-model=pic',
    *flags,
    t.source,
  )
end

# Find duplicate object files (even if in different directories), because a static library
# with duplicate names causes the following runtime warning on macOS:
#
#     warning: (arm64)  skipping debug map object with duplicate name and timestamp
#
object_file_names = OBJECT_FILES.map { |f| File.basename(f) }
if (duplicated_object_files = object_file_names.select { |f| object_file_names.count(f) > 1 }).any?
  raise "Duplicate object files detected: #{duplicated_object_files.inspect}"
end

require 'tempfile'

%w[debug sanitized release].each do |mode|
  task "set_build_#{mode}" do
    previous_mode = current_build_mode
    Rake::Task[:clean].invoke if previous_mode != mode
    ENV['BUILD'] = mode
    File.write('.build', mode) unless File.file?('.build') && previous_mode == mode
  end
end

task libnatalie: [
       :update_submodules,
       :check_build_dependencies,
       :build_dir,
       'build/zlib/libz.a',
       'build/onigmo/lib/libonigmo.a',
       'build/libprism.a',
       "build/libprism.#{SO_EXT}",
       'build/generated/numbers.rb',
       RUBYGEMS_PACKAGE,
       DEFAULT_GEM_SPECS,
       :bundled_gems,
       :primary_objects,
       :ruby_objects,
       :special_objects,
       'build/libnatalie.a',
       "build/libnatalie_base.#{SO_EXT}",
       :write_compile_database,
     ]

# libnat is the parser and compiler, needed for the REPL.
task libnat: ["build/libnat.#{SO_EXT}"]

task :build_dir do
  mkdir_p 'build/generated' unless File.exist?('build/generated')
end

task build_test_support: ["build/test/support/ffi_stubs.#{SO_EXT}"]

multitask primary_objects: PRIMARY_OBJECT_FILES
multitask ruby_objects: RUBY_OBJECT_FILES
multitask special_objects: SPECIAL_OBJECT_FILES

file 'build/libnatalie.a' => %w[build/libnatalie_base.a build/onigmo/lib/libonigmo.a] do |t|
  apple_libtool = system('libtool -V 2>&1 | grep Apple 2>&1 >/dev/null')
  if apple_libtool
    sh "libtool -static -o #{t.name} #{t.sources.join(' ')}"
  else
    ar_script = ["create #{t.name}"]
    t.sources.each { |source| ar_script << "addlib #{source}" }
    ar_script << 'save'
    ENV['AR_SCRIPT'] = ar_script.join("\n")
    sh 'echo "$AR_SCRIPT" | ar -M'
  end
end

# The Rust standard crates (core, alloc, compiler_builtins) the runtime
# object depends on, plus its panic handler and global allocator.
RUST_SUPPORT_ARCHIVE = 'build/libnatalie_rust_support.a'

file RUST_SUPPORT_ARCHIVE => %w[src/rust_support.rs Rakefile] do |t|
  mkdir_p File.dirname(t.name)
  sh(
    ENV.fetch('RUSTC', 'rustc'),
    '--edition=2021',
    '--crate-type=staticlib',
    '--crate-name=natalie_rust_support',
    '-C',
    'panic=abort',
    '-C',
    'relocation-model=pic',
    *(current_build_mode == 'release' ? %w[-C opt-level=3] : []),
    '-o',
    t.name,
    'src/rust_support.rs',
  )
end

def combine_archives(target, sources)
  if system('libtool -V 2>&1 | grep Apple 2>&1 >/dev/null')
    sh "libtool -static -o #{target} #{sources.join(' ')}"
  else
    ar_script = ["create #{target}"]
    sources.each { |source| ar_script << "addlib #{source}" }
    ar_script << 'save'
    ENV['AR_SCRIPT'] = ar_script.join("\n")
    sh 'echo "$AR_SCRIPT" | ar -M'
  end
end

file 'build/libnatalie_base.a' => OBJECT_FILES + HEADERS + ['Rakefile', RUST_SUPPORT_ARCHIVE] do |t|
  objects = "#{t.name}.objects.tmp"
  archive = "#{t.name}.tmp"
  rm_f [objects, archive]
  sh "ar rcs #{objects} #{OBJECT_FILES}"
  combine_archives(archive, [objects, RUST_SUPPORT_ARCHIVE])
  rm_f objects
  mv archive, t.name
end

file "build/libnatalie_base.#{SO_EXT}" =>
       OBJECT_FILES + HEADERS + ['Rakefile', RUST_SUPPORT_ARCHIVE, 'build/onigmo/lib/libonigmo.a'] do |t|
  flags = shared_c_link_flags
  flags = [*flags, "-Wl,-install_name,@rpath/#{File.basename(t.name)}"] if RUBY_PLATFORM.include?('darwin')
  sh "#{cc} #{flags.join(' ')} -fPIC -o #{t.name} " \
       "#{OBJECT_FILES} #{RUST_SUPPORT_ARCHIVE} build/onigmo/lib/libonigmo.a -lm"
end

ONIGMO_SOURCES = (Dir['ext/onigmo/enc/*.c'] + Dir['ext/onigmo/*.c']).freeze
ONIGMO_INPUTS = (Dir['ext/onigmo/**/*'] + ['Rakefile']).select { |path| File.file?(path) }.freeze

file 'build/onigmo/lib/libonigmo.a' => ONIGMO_INPUTS do
  build_dir = File.expand_path('build/onigmo', __dir__)
  rm_rf build_dir
  mkdir_p "#{build_dir}/lib"
  mkdir_p "#{build_dir}/include"
  mkdir_p "#{build_dir}/obj"
  objects =
    ONIGMO_SOURCES.map do |source|
      object = "#{build_dir}/obj/#{File.basename(source, '.c')}.o"
      sh(
        *Shellwords.split(cc),
        '-std=gnu17',
        '-fPIC',
        '-DNOT_RUBY',
        '-DUNALIGNED_WORD_ACCESS=0',
        '-Iext/onigmo',
        '-Iext/onigmo/compat',
        '-Iext/onigmo/enc/unicode/17.0.0',
        '-c',
        source,
        '-o',
        object,
      )
      object
    end
  rm_f "#{build_dir}/lib/libonigmo.a"
  sh 'ar', 'rcs', "#{build_dir}/lib/libonigmo.a", *objects
  cp 'ext/onigmo/onigmo.h', "#{build_dir}/include/onigmo.h"
end

file 'build/zlib/libz.a' do
  build_dir = File.expand_path('build/zlib', __dir__)
  rm_rf build_dir
  cp_r 'ext/zlib', build_dir
  sh <<-SH
    cd #{build_dir} && \
    ./configure && \
    make -j
  SH
end

file 'build/generated/numbers.rb' => ['Rakefile'] do |t|
  mkdir_p File.dirname(t.name)
  # Fixnums are 63-bit tagged integers.
  File.write(t.name, "NAT_MAX_FIXNUM = #{(1 << 62) - 1}\nNAT_MIN_FIXNUM = #{-(1 << 62)}\n")
end

file 'build/generated/platform.c' => OBJECT_FILES - ['build/generated/platform.c.o'] do |t|
  git_revision = `git show --pretty=%H --quiet`.chomp
  File.write(t.name, <<~END)
    const char *nat_ruby_platform = #{RUBY_PLATFORM.inspect};
    const char *nat_ruby_release_date = "#{Time.now.strftime('%Y-%m-%d')}";
    const char *nat_ruby_revision = "#{git_revision}";
  END
end

file 'build/generated/platform.c.o' => 'build/generated/platform.c' do |t|
  sh "#{cc} -g -fPIC -c -o #{t.name} #{t.name.pathmap('%d/%n')}"
end

file 'build/generated/builtin_files.rs' => ['Rakefile'] + RUBY_SOURCES do |t|
  mkdir_p File.dirname(t.name)
  names = RUBY_SOURCES.map { |path| path.sub(%r{^src/}, '').sub(/\.rb$/, '') }.grep(%r{^([a-z0-9_]+/)?[a-z0-9_]+$}).sort
  # 'exception' must come first; 'argf' depends on Enumerable and IO.
  names = ['exception'] + (names - %w[exception argf]) + ['argf']
  functions = names.map { |name| "nat_init_#{name.tr('/', '_')}" }
  File.write(t.name, <<~RUST)
    // DO NOT EDIT THIS FILE BY HAND! The Rakefile generates it.

    use crate::{Status, Value};
    use core::ffi::CStr;

    type Initializer = unsafe extern "C" fn(crate::env::EnvRef, Value, *mut u64) -> Status;

    extern "C" {
    #{functions.map { |function| "    fn #{function}(env: crate::env::EnvRef, receiver: Value, outcome: *mut u64) -> Status;" }.join("\n")}
    }

    pub(crate) static BUILTIN_FILES: [(&CStr, Initializer); #{names.size}] = [
    #{names.zip(functions).map { |name, function| "    (c#{name.inspect}, #{function})," }.join("\n")}
    ];
  RUST
end

file 'build/generated/bindings.rs' => ['lib/natalie/compiler/binding_gen.rb'] do |t|
  mkdir_p File.dirname(t.name)
  sh "ruby lib/natalie/compiler/binding_gen.rb > #{t.name}"
end

COMPILER_INPUTS =
  LIBNAT_SOURCES + [DEFAULT_GEM_SPECS, *DEFAULT_GEM_ARTIFACTS, MRI_COMPILER] + %w[Rakefile build/libnatalie.a]

file STAGE1_COMPILER => COMPILER_INPUTS do |t|
  build_stage(t.name, RbConfig.ruby, MRI_COMPILER)
end

file STAGE2_COMPILER => [STAGE1_COMPILER] + COMPILER_INPUTS do |t|
  build_stage(t.name, STAGE1_COMPILER)
end

task :rubygems_cache do
  Rake::Task['build/rubygems-cache/manifest.json'].invoke if current_build_mode == 'release'
end

file 'build/rubygems-cache/manifest.json' => [
       STAGE1_COMPILER,
       RUBYGEMS_PACKAGE,
       *BUNDLED_GEM_INSTALLATIONS,
       *HEADERS,
     ] do
  Dir.mktmpdir('rubygems-build-', 'build') do |directory|
    # A clean install or package build has no bin/natalie symlink yet.
    sh(
      {
        'GEM_HOME' => File.expand_path('gem-home', directory),
        'GEM_PATH' => nil,
        'NAT_GEMSPEC_COMPILER' => File.expand_path(STAGE1_COMPILER),
      },
      STAGE1_COMPILER,
      "--precompile-rubygems=#{BOOTSTRAP_CACHE}/rubygems",
    )
  end
end

def package_images
  images = {
    'bin/natalie-bundle' => BUNDLE_CLI,
    'bin/natalie-gem' => GEM_CLI,
    'build/natalie-gem-resolve' => 'build/natalie-gem-resolve',
    "build/libnat.#{SO_EXT}" => "build/libnat.#{SO_EXT}",
    "build/libnatalie_base.#{SO_EXT}" => "build/libnatalie_base.#{SO_EXT}",
  }

  require_relative 'tools/embedded_llvm'
  directory = 'build/package/bin'
  mkdir_p directory
  env = {}
  # The Nix linker injects its own glibc and ELF interpreter. Relink the
  # shipped tools and shared runtime with the host driver, keeping the
  # development binaries and their cached objects intact.
  if RUBY_PLATFORM.include?('linux') && ENV['NAT_PACKAGE_LIBDIRS'] && File.executable?('/usr/bin/cc')
    paths = ENV.fetch('NAT_PACKAGE_LIBDIRS').split(':')
    flags = paths.flat_map { |path| ["-L#{path}", "-Wl,-rpath,#{path}"] }
    env['CC'] = ['env', 'PATH=/usr/bin:/bin', '/usr/bin/cc', *flags].shelljoin
    images['build/libnatalie_base.so'] = 'build/package/libnatalie_base.so'
    sh(
      { 'PATH' => '/usr/bin:/bin' },
      '/usr/bin/cc',
      *flags,
      '-shared',
      '-o',
      images['build/libnatalie_base.so'],
      *OBJECT_FILES,
      RUST_SUPPORT_ARCHIVE,
      'build/onigmo/lib/libonigmo.a',
      '-lm',
    )
    images['bin/natalie-bundle'] = "#{directory}/natalie-bundle"
    images['bin/natalie-gem'] = "#{directory}/natalie-gem"
    images['build/natalie-gem-resolve'] = "#{directory}/natalie-gem-resolve"
    build_gem_command(images['bin/natalie-bundle'], 'bundle', '-I', 'build/stdlib/lib', env:)
    build_gem_command(images['bin/natalie-gem'], 'gem', env:)
    build_gem_resolver(images['build/natalie-gem-resolve'], env:)
  end
  images['bin/natalie'] = "#{directory}/natalie"
  build_stage(images['bin/natalie'], RbConfig.ruby, MRI_COMPILER, embedded: true, env:)
  images
end

def build_stage(output, *compiler, embedded: false, env: {})
  puts "Building #{output}"
  bin_dir = File.dirname(output)
  mkdir_p bin_dir
  cache = File.join(File.dirname(bin_dir), 'cache')
  mkdir_p cache
  fingerprint = Digest::SHA256.new
  COMPILER_INPUTS
    .flat_map { |path| File.directory?(path) ? Dir.glob("#{path}/**/*") : path }
    .select { |path| File.file?(path) }
    .sort
    .each { |path| fingerprint.update(path).update(Digest::SHA256.file(path).digest) }
  identity = File.expand_path('compiler_identity.rb', cache)
  config = "NATALIE_COMPILER_FINGERPRINT = #{fingerprint.hexdigest.inspect}.freeze\n"
  revision = `git rev-parse --short=9 HEAD 2>/dev/null`.strip
  date = ENV.fetch('NAT_BUILD_DATE') { Time.now.utc.strftime('%Y-%m-%d') }
  platform = RUBY_PLATFORM.sub(/-darwin.*/, '-darwin').sub(/-linux-gnu$/, '-linux')
  suffix = ENV['NAT_NIGHTLY'] == 'true' ? '-nightly' : ''
  details = revision.empty? ? date : "#{date} revision #{revision}"
  build_info = "#{suffix} (#{details}) [#{platform}]"
  config << "NATALIE_BUILD_INFO = #{build_info.inspect}.freeze\n"
  config << "ENV['CC'] ||= #{ENV.fetch('NAT_CONFIG_CC').inspect}\n" if ENV['NAT_CONFIG_CC']
  if embedded
    config << "NATALIE_EMBEDDED_LLVM = #{EmbeddedLLVM.config('--version').inspect}.freeze\n"
    env['NAT_LD_FLAGS'] = [ENV['NAT_LD_FLAGS'], EmbeddedLLVM.flags.shelljoin].compact.join(' ')
    cache = BOOTSTRAP_CACHE
  end
  File.write(identity, config)
  Dir.mktmpdir('natalie-', bin_dir) do |directory|
    temporary = File.join(directory, 'natalie')
    sh(env, *compiler, '--disable-gems', "--build-dir=#{cache}", '-r', identity, '-c', temporary, MRI_COMPILER)
    mv temporary, output
  end
end

file "build/libnat.#{SO_EXT}" => COMPILER_INPUTS do |t|
  puts "Building #{t.name}"
  sh(
    { 'CC' => cc, 'NAT_CFLAGS' => extra_c_flags.join(' ') },
    RbConfig.ruby,
    MRI_COMPILER,
    '--disable-gems',
    '-c',
    t.name,
    "--build-dir=#{BOOTSTRAP_CACHE}",
    '--compilation-type=shared-object',
    'lib/libnat_api.rb',
  )
end

file RUBYGEMS_PACKAGE => %w[
       ext/rubygems
       ext/rubygems/lib/rubygems.rb
       ext/rubygems/lib/rubygems/installer.rb
       ext/rubygems/lib/rubygems/specification.rb
       ext/rubygems/lib/rubygems/specification_record.rb
       ext/rubygems/lib/rubygems/resolver/activation_request.rb
       ext/rubygems-patches/natalie.patch
       Rakefile
     ] do
  Dir.mktmpdir('rubygems-', 'build') do |directory|
    staged = File.join(directory, 'rubygems')
    lib = File.join(staged, 'lib')
    mkdir_p lib
    cp_r %w[ext/rubygems/lib/rubygems.rb ext/rubygems/lib/rubygems], lib
    sh 'patch', '-d', staged, '-p1', '-i', File.expand_path('ext/rubygems-patches/natalie.patch')
    commands = Dir.glob('rubygems/commands/*_command.rb', base: lib).sort
    clauses =
      commands.map do |path|
        name = File.basename(path, '_command.rb')
        "    when #{name.dump}\n      require #{path.delete_suffix('.rb').dump}\n"
      end
    File.write(File.join(lib, 'rubygems/natalie_commands.rb'), <<~RUBY)
      module Gem::NatalieCommands
        private

        def load_and_instantiate(name)
          case name.to_s
      #{clauses.join.chomp}
          end
          super
        end
      end
    RUBY
    rm_rf 'build/rubygems'
    mv staged, 'build/rubygems'
  end
end

task gem_resolver: ['build/natalie-gem-resolve', BUNDLE_CLI]

file BUNDLE_CLI =>
       COMPILER_INPUTS +
         [
           RUBYGEMS_PACKAGE,
           'exe/natalie-bundle.rb',
           'exe/natalie-gem-extension.rb',
           'exe/natalie-gem-precompile.rb',
           'lib/rbconfig.rb',
           'lib/pathname.rb',
           'lib/ffi.rb',
           'lib/ffi.rs',
           'lib/rubygems/defaults/natalie.rb',
         ] do |t|
  build_gem_command(t.name, 'bundle', '-I', 'build/stdlib/lib')
end

file GEM_CLI =>
       COMPILER_INPUTS +
         %w[
           exe/natalie-gem.rb
           exe/natalie-gem-extension.rb
           exe/natalie-gem-precompile.rb
           lib/rubygems/defaults/natalie.rb
           lib/ffi.rb
           lib/ffi.rs
         ] + [RUBYGEMS_PACKAGE] do |t|
  build_gem_command(t.name, 'gem')
end

def build_gem_command(output, name, *options, env: {})
  puts "Building #{output}"
  Dir.mktmpdir("#{name}-cli-", 'build') do |directory|
    temporary = File.join(directory, File.basename(output))
    sh(
      {
        **env,
        'GEM_HOME' => File.expand_path('gem-home', directory),
        'RUBYOPT' => nil,
        'RUBYLIB' => nil,
        'BUNDLER_SETUP' => nil,
        'NAT_LD_FLAGS' => [ENV['NAT_LD_FLAGS'], '-rdynamic'].compact.join(' '),
      },
      RbConfig.ruby,
      MRI_COMPILER,
      '--disable-gems',
      '--defer-runtime-eval-errors',
      '-I',
      'build/rubygems/lib',
      *options,
      "--build-dir=#{BOOTSTRAP_CACHE}",
      '-c',
      temporary,
      "exe/natalie-#{name}.rb",
    )
    mv temporary, output
  end
end

file 'build/natalie-gem-resolve' =>
       COMPILER_INPUTS +
         [
           RUBYGEMS_PACKAGE,
           'exe/natalie-gem-resolve',
           'lib/rubygems/defaults/natalie.rb',
           'lib/ffi.rb',
           'lib/ffi.rs',
         ] do |t|
  build_gem_resolver(t.name)
end

def build_gem_resolver(output, env: {})
  puts "Building #{output}"
  Dir.mktmpdir('gem-resolver-', 'build') do |directory|
    temporary = File.join(directory, 'natalie-gem-resolve')
    sh(
      { **env, 'NAT_LD_FLAGS' => [ENV['NAT_LD_FLAGS'], '-rdynamic'].compact.join(' ') },
      RbConfig.ruby,
      MRI_COMPILER,
      '--disable-gems',
      "--build-dir=#{BOOTSTRAP_CACHE}",
      '--build-quietly',
      '-c',
      temporary,
      'exe/natalie-gem-resolve',
    )
    mv temporary, output
  end
end

file DEFAULT_GEM_SPECS => [
       'Rakefile',
       *DEFAULT_GEM_ARTIFACTS,
       *DEFAULT_GEMS.keys.map { |name| "build/stdlib/#{name}" },
     ] do |t|
  Dir.mktmpdir('default-specs-', 'build/stdlib') do |directory|
    staged = File.join(directory, 'default')
    mkdir_p staged
    entries =
      DEFAULT_GEMS.map do |name, artifacts|
        spec = Dir.chdir("build/stdlib/#{name}") { Gem::Specification.load("#{name}.gemspec") }
        features =
          artifacts.flat_map do |path|
            next [] unless path.start_with?("#{STDLIB_LIB}/")
            File.directory?(path) ? Dir.glob("#{path}/**/*.{rb,natext}") : [path].grep(/\.(?:rb|natext)\z/)
          end
        unless spec.executables.empty?
          bin_dir = File.join('build/stdlib/gems', spec.full_name, spec.bindir)
          mkdir_p bin_dir
          spec.executables.each { |exe| cp File.join('build/stdlib', name, spec.bindir, exe), bin_dir }
        end
        spec.files = features.sort.map { |path| path.delete_prefix('build/stdlib/') }
        source = spec.to_ruby
        File.write(File.join(staged, spec.spec_name), source)
        embedded = source.lines.reject { |line| line.start_with?('# stub:') }.join
        "[#{spec.spec_name.dump}, (begin\n#{embedded}\nend)]"
      end
    # Embed the same metadata in programs that use RubyGems.
    registry = File.join(directory, 'default_specs.rb')
    File.write(registry, "Natalie::DefaultGems.register([\n#{entries.join(",\n")}\n])\n")
    mkdir_p File.dirname(DEFAULT_GEM_SPEC_DIR)
    rm_rf DEFAULT_GEM_SPEC_DIR
    mv staged, DEFAULT_GEM_SPEC_DIR
    mv registry, t.name
  end
end

rule '.c.o' => %w[
       src/%n
       Rakefile
       include/natalie_c_extension.h
       include/natalie/cext/ruby.h
       include/natalie/cext/ruby/encoding.h
       include/natalie/cext/ruby/re.h
       build/onigmo/include/onigmo.h
     ] do |t|
  optimize =
    current_build_mode == 'release' && %w[src/c_extension.c src/gc_lock.c src/thread_locals.c].include?(t.source.to_s)
  # Recent Nix clang defaults to TLSDESC. New linkers then require
  # GLIBC_ABI_GNU2_TLS even on systems that support the older TLS ABI.
  tls = '-mtls-dialect=gnu' if ENV['NAT_PACKAGE_LIBDIRS'] && RUBY_PLATFORM.start_with?('x86_64-linux')
  sh "#{cc} -I include -I build/onigmo/include -g -fPIC #{tls} #{'-O3' if optimize} #{c_sanitizer_flags} -c -o #{t.name} #{t.source}"
end

def c_sanitizer_flags
  ENV['BUILD'] == 'sanitized' ? "#{Natalie::Compiler::Flags::SANITIZE_FLAG} -fno-omit-frame-pointer" : ''
end

rule '.rb.o' => ['src/%{build\/generated/,}X', 'Rakefile', MRI_COMPILER] + LIBNAT_SOURCES + HEADERS do |t|
  subdir = File.dirname(t.name)
  mkdir_p(subdir) unless File.directory?(subdir)
  # RbConfig locates the checkout compiler even when the program runs elsewhere.
  source = t.source == 'src/rbconfig.rb' ? File.expand_path(t.source) : t.source
  sh(
    { 'NAT_CFLAGS' => extra_c_flags.join(' '), 'CC' => cc },
    RbConfig.ruby,
    MRI_COMPILER,
    '--disable-gems',
    '--build-dir=build/runtime',
    '--build-quietly',
    '--compilation-type=object',
    '-c',
    t.name,
    source,
  )
end

file "build/libprism.#{SO_EXT}" => ['build/libprism.a']

file 'build/libprism.a' => ["build/prism/ext/prism/prism.#{DL_EXT}"] do
  build_dir = File.expand_path('build/prism', __dir__)
  cp "#{build_dir}/build/libprism.a", File.expand_path('build', __dir__)
  cp "#{build_dir}/build/libprism.#{SO_EXT}", File.expand_path('build', __dir__)
end

file "build/prism/ext/prism/prism.#{DL_EXT}" =>
       Rake::FileList[
         'ext/prism/**/*.{h,c,rb}',
         'ext/prism/templates/lib/prism/serialize.rb.erb',
         'ext/prism-patches/fast-string-io.patch'
       ] do
  build_dir = File.expand_path('build/prism', __dir__)

  mkdir_p File.dirname(build_dir)
  rm_rf build_dir
  cp_r 'ext/prism', build_dir
  sh 'patch', '-d', build_dir, '-p1', '-i', File.expand_path('ext/prism-patches/fast-string-io.patch')

  sh <<-SH
    cd #{build_dir} && \
    PRISM_FFI_BACKEND=true rake templates
    cd #{build_dir} && \
    make && \
    cd ext/prism && \
    ruby extconf.rb && \
    make -j
  SH
end

file "build/test/support/ffi_stubs.#{SO_EXT}" => 'test/support/ffi_stubs.c' do |t|
  mkdir_p 'build/test/support'
  sh "#{cc} #{shared_c_link_flags.join(' ')} -fPIC -o #{t.name} #{t.source}"
end

def shared_c_link_flags
  flags = Natalie::Compiler::Flags::LIBNAT_AND_REPL_LINK_FLAGS
  RUBY_PLATFORM.include?('darwin') ? flags : flags - ['-Wl,-undefined,dynamic_lookup']
end

desc 'Check the native toolchain and library dependencies'
task :check_build_dependencies do
  require 'open3'
  require_relative 'lib/natalie/compiler/native_build/pkg_config'
  require_relative 'lib/natalie/compiler/backends/llvm_backend/native'

  begin
    build_command(Shellwords.split(cc) + ['--version'], 'C compiler')
    build_command([ENV.fetch('RUSTC', 'rustc'), '--version'], 'Rust compiler')
    Natalie::Compiler::LlvmBackend::Native.new
    packages = Natalie::Compiler::NativeBuild::PkgConfig
    Dir.mktmpdir('natalie-dependencies') do |directory|
      probes = {
        packages::OPENSSL => %w[openssl/asn1.h ASN1_STRING_free(0);],
        'libffi' => ['ffi.h', 'ffi_cif cif; ffi_prep_cif(&cif, FFI_DEFAULT_ABI, 0, &ffi_type_void, 0);'],
        'yaml-0.1' => %w[yaml.h yaml_get_version_string();],
      }
      probes.each do |package, (header, statement)|
        input = File.join(directory, 'check.c')
        File.write(input, "#include <#{header}>\nint main(void) { #{statement} return 0; }\n")
        command = [
          *Shellwords.split(cc),
          *Shellwords.split(extra_c_flags.join(' ')),
          *packages.query(package, '--cflags'),
          input,
          *packages.query(package, '--libs'),
          '-o',
          File.join(directory, 'check'),
        ]
        build_command(command, "#{package} headers and libraries")
      end
    end
  rescue Natalie::Compiler::CompileError => e
    abort e.message
  end
end

def build_command(command, dependency)
  output, status = Open3.capture2e(*command)
  return if status.success?

  raise Natalie::Compiler::CompileError, "Cannot use #{dependency}. Ran #{command.shelljoin}.\n#{output}"
rescue Errno::ENOENT => e
  raise Natalie::Compiler::CompileError,
        "Cannot find #{dependency} #{command.first.inspect} on PATH=#{ENV['PATH']}: #{e.message}"
end

task :tidy_internal do
  sh 'clang-tidy',
     '--warnings-as-errors=*',
     *PRIMARY_SOURCES.exclude('src/dtoa.c'),
     '--',
     '-I',
     'include',
     '-I',
     'build/onigmo/include',
     '-fPIC'
end

task :update_submodules do
  sh 'git submodule update --init --recursive' unless ENV['SKIP_SUBMODULE_UPDATE']
end

def ccache_exists?
  return @ccache_exists if defined?(@ccache_exists)
  @ccache_exists = system('command -v ccache 2>&1 > /dev/null')
end

def cc
  @cc ||=
    if ENV['CC']
      ENV['CC']
    elsif ccache_exists?
      'ccache cc'
    else
      'cc'
    end
end

def extra_c_flags
  flags = ['-fPIC'] # needed for repl
  if RUBY_PLATFORM =~ /darwin/
    # needed for Process.groups to return more than 16 groups on macOS
    flags += ['-D_DARWIN_C_SOURCE']
  end
  flags + Array(ENV['NAT_CFLAGS'])
end

def current_build_mode
  return DEFAULT_BUILD_MODE unless File.exist?('.build')

  File.read('.build').strip
end
