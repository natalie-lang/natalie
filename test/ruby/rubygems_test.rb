require 'fileutils'
require 'json'
require 'rubygems'
require 'socket'
require_relative '../support/runtime_test_helper'
require_relative '../../lib/natalie/bundled_gems'

class RubyGemsTest < Minitest::Test
  include RuntimeTestHelper

  parallelize_me!

  def test_checkout_gem_launcher_uses_only_a_current_binary
    Dir.mktmpdir do |root|
      %w[bin exe lib/natalie lib/rubygems build/rubygems/lib].each { |dir| FileUtils.mkdir_p(File.join(root, dir)) }
      %w[exe/natalie exe/natalie-gem.rb lib/ffi.rb Rakefile build/libnatalie.a].each do |path|
        FileUtils.touch(File.join(root, path))
      end
      launcher = File.join(root, 'bin/gem')
      FileUtils.cp(File.join(ROOT, 'bin/gem'), launcher)
      compiler = File.join(root, 'bin/natalie')
      cli = File.join(root, 'build/natalie-gem')
      File.write(compiler, "#!/bin/sh\necho compiler\n")
      File.chmod(0o755, compiler)
      assert_equal "compiler\n", Open3.capture3(launcher, 'install', 'rack').first
      File.write(cli, %Q(#!/bin/sh\necho "cli $*"\n))
      File.chmod(0o755, cli)
      assert_equal "cli install rack\n", Open3.capture3(launcher, 'install', 'rack').first
      FileUtils.touch(File.join(root, 'exe/natalie-gem.rb'), mtime: Time.now + 10)
      assert_equal "compiler\n", Open3.capture3(launcher, 'install', 'rack').first
    end
  end

  def test_installed_and_add_spec_skip_unrelated_gemspecs
    code = <<~'RUBY'
      require 'rubygems'
      require 'rubygems/resolver'
      unrelated = Gem::Specification.new('unrelated', '1')
      def unrelated.to_spec
        raise 'loaded unrelated gemspec'
      end
      record = Gem::Specification.specification_record
      record.stubs.unshift(unrelated)
      spec = Gem::Specification.new('sample', '1')
      request = Gem::Resolver::ActivationRequest.new(spec, nil)
      p request.installed?
      record.add_spec(spec)
      record.add_spec(spec)
      p request.installed?
      p record.stubs.count { |stub| stub.name == 'sample' }

      lazy = Gem::SpecificationRecord.new([])
      lazy.stubs.unshift(unrelated)
      lazy.add_spec(spec)
      lazy.add_spec(spec)
      p lazy.stubs.count { |stub| stub.name == 'sample' }
    RUBY
    stdout, stderr, status = run_cli('-e', code)
    assert status.success?, stderr
    assert_equal "false\ntrue\n1\n1\n", stdout
  end

  def test_installer_validates_generated_gemspecs
    Dir.mktmpdir do |dir|
      script = File.join(dir, 'validate.rb')
      File.write(script, <<~'RUBY')
        require 'rubygems'
        require 'rubygems/installer'
        require 'natalie/gemspec_loader'
        installer = Gem::Installer.allocate
        def installer.spec
          @spec ||= Gem::Specification.new do |s|
            s.name = 'sample'
            s.version = '1.0'
            s.summary = 'Sample'
            s.authors = ['Natalie']
          end
        end
        begin
          installer.ensure_loadable_spec
        rescue Gem::InstallError => e
          puts e.message
        end
        Gem.natalie_gemspec_loader = Natalie::GemspecLoader.new(ARGV.first)
        installer.ensure_loadable_spec
        puts 'valid'
        spec = installer.spec
        path = File.join(ARGV.first, 'specifications', 'sample-1.0.gemspec')
        FileUtils.mkdir_p(File.dirname(path))
        File.binwrite(path, spec.to_ruby_for_cache)
        reader = Natalie::GemspecLoader.new(File.join(ARGV.first, 'reader'))
        def reader.compile(*) = raise('expected an installed gemspec library')
        Gem.natalie_gemspec_loader.install(path)
        puts reader.call(path).full_name
        reader.remove(path)
        raise 'library left behind' unless Dir.empty?(File.join(File.dirname(path), 'natalie'))
        def spec.to_ruby_for_cache
          'nil'
        end
        begin
          installer.ensure_loadable_spec
        rescue Gem::InstallError => e
          puts e.message
        end
      RUBY
      stdout, stderr, status = run_cli('--disable-gems', script, dir)
      assert status.success?, stderr
      assert_equal <<~OUTPUT, stdout
        Validating an installed gem requires Natalie's gemspec loader
        valid
        sample-1.0
        The specification for sample-1.0 is corrupt (Gem::InvalidSpecificationException)
      OUTPUT
    end
  end

  def test_gem_patch_range_applies_to_multiple_stable_versions
    Dir.mktmpdir do |dir|
      curl = File.join(dir, 'curl')
      File.write(curl, <<~'SH')
        #!/bin/sh
        set -e
        while [ "$1" != --output ]; do shift; done
        cp "$NATALIE_PATCH_FIXTURES/${3##*/}" "$2"
      SH
      File.chmod(0o755, curl)
      File.write(File.join(dir, 'index.json'), <<~JSON)
        {"example":{"patches":[
          {"file":"example-1.0.patch","versions":[">= 1.0","<= 1.2"]},
          {"file":"future.patch","versions":[">= 2.0"],"natalie":["> ENGINE"]},
          {"file":"example-1.0.patch","versions":["= 2.0"],"natalie":[">= ENGINE","<= ENGINE"]},
          {"file":"example-1.0.patch","versions":["= 2.2"],"natalie":[">= 0","< ENGINE"]}
        ]},"next":{"patches":[
          {"file":"example-1.0.patch","versions":["= 1.0.3"],"possible_versions":[">= 1.0.3"]},
          {"file":"specific.patch","versions":["= 1.1.0"]},
          {"file":"future.patch","versions":["= 0.9"],"possible_versions":[">= 1.0"],"natalie":["> ENGINE"]}
        ]}}
      JSON
      File.write(File.join(dir, 'example-1.0.patch'), <<~PATCH)
        --- a/example.rb
        +++ b/example.rb
        @@ -1 +1 @@
        -before
        +after
      PATCH
      File.write(
        File.join(dir, 'specific.patch'),
        File.read(File.join(dir, 'example-1.0.patch')).sub('+after', '+specific'),
      )
      code = <<~'RUBY'
        require 'rubygems'
        require 'natalie/gem_patches'

        index = File.join(ARGV.fetch(0), 'index.json')
        File.write(index, File.read(index).gsub('ENGINE', RUBY_ENGINE_VERSION))
        %w[1.0 1.2 1.1.pre 1.3 2.0 2.1 2.2].each do |version|
          directory = File.join(ARGV.fetch(0), version)
          Dir.mkdir(directory)
          path = File.join(directory, 'example.rb')
          File.write(path, "before\n")
          Natalie::GemPatches.apply(Gem::Specification.new('example', version), directory)
          puts "#{version}: #{File.read(path).strip}"
        end
        [['1.0.9', 'before'], ['1.1.0', 'before'], ['2.0', 'changed'], ['0.8', 'before']].each do |version, content|
          path = File.join(ARGV.fetch(0), 'example.rb')
          File.write(path, content + "\n")
          Natalie::GemPatches.apply(Gem::Specification.new('next', version), ARGV.fetch(0))
          puts "fallback: #{File.read(path).strip}"
        end
      RUBY
      env = { 'PATH' => "#{dir}#{File::PATH_SEPARATOR}#{ENV.fetch('PATH')}", 'NATALIE_PATCH_FIXTURES' => dir }
      stdout, stderr, status = run_cli('--disable-gems', '-e', code, '--', dir, env:)
      assert status.success?, stderr
      assert_includes stderr, 'did not apply to next-2.0'
      assert_equal ["fallback: after\n", "fallback: specific\n", "fallback: changed\n", "fallback: before\n"],
                   stdout.lines.grep(/^fallback:/)
      assert_equal ["2.0: after\n", "2.1: before\n", "2.2: before\n"], stdout.lines.grep(/^2\./)
      assert_equal ["1.0: after\n", "1.2: after\n", "1.1.pre: before\n", "1.3: before\n"], stdout.lines.grep(/^1\./)
    end
  end

  def test_extension_configuration_can_activate_an_installed_dependency
    skip 'requires a bootstrapped compiler' if File.binread(NAT_BINARY, 2) == '#!'

    Dir.mktmpdir do |dir|
      home, source, destination = %w[gems source destination].map { |name| File.join(dir, name) }
      FileUtils.mkdir_p([source, destination])
      install_gem(home, 'implicit_dependency', '1.0', 'ImplicitDependency = :ready')
      install_gem(home, 'natalie_build_dependency', '1.0', 'BuildDependency = :ready')
      File.write(File.join(source, 'extconf.rb'), <<~'RUBY')
        require 'mkmf'
        require 'implicit_dependency'
        abort 'implicit dependency did not load' unless ImplicitDependency == :ready
        requirement = '~> 1.0'
        gem 'natalie_build_dependency', requirement
        require 'natalie_build_dependency'
        abort 'dependency did not load' unless BuildDependency == :ready
        $INSTALLFILES << ['include/*.h', '$(rubylibdir)']
        $VPATH << '$(srcdir)/nested'
        $srcs = ['nested/build_fixture.c']
        create_makefile('native/build_fixture')
      RUBY
      FileUtils.mkdir_p(File.join(source, 'nested'))
      File.write(File.join(source, 'nested/build_fixture.c'), <<~'C')
        #include <ruby.h>
        #include <ruby/internal/symbol.h>
        #include <ruby/re.h>
        #include <ruby/vm.h>
        static void first(ruby_vm_t *vm) { if (vm) puts("first"); }
        static void second(ruby_vm_t *vm) { if (vm) puts("second"); }
        static VALUE eighth(VALUE self, VALUE a, VALUE b, VALUE c, VALUE d, VALUE e, VALUE f, VALUE g, VALUE h) {
            return h;
        }
        void Init_build_fixture(void) {
            rb_define_global_function("eighth", eighth, 8);
            RUBY_DATA_FUNC cleanup = free;
            cleanup(NULL);
            ruby_vm_at_exit(first);
            ruby_vm_at_exit(second);
            VALUE array = rb_ary_new();
            rb_ary_push(array, rb_id2sym(rb_intern("ready")));
            if (rb_array_len(array) == 1 && rb_ary_entry(array, 0) == ID2SYM(rb_intern("ready")))
                puts("ready");
        }
      C
      FileUtils.mkdir_p(File.join(source, 'include'))
      File.write(File.join(source, 'include/fixture.h'), "#define FIXTURE 1\n")
      builder = File.join(ROOT, 'exe/natalie-gem-extension.rb')
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      stdout, stderr, status = run_cli('--disable-gems', builder, source, destination, 'build-fixture', source, env:)
      assert status.success?, stdout + stderr
      assert File.file?(File.join(destination, 'native/build_fixture.natext'))
      stdout, stderr, status =
        run_cli(
          '-I',
          destination,
          '-e',
          "require 'native/build_fixture'; abort unless eighth(1,2,3,4,5,6,7,8) == 8",
          env:,
        )
      assert status.success?, stderr
      assert_equal %w[ready second first], stdout.lines.map(&:strip)
      assert_equal "#define FIXTURE 1\n", File.read(File.join(destination, 'native/include/fixture.h'))
    end
  end

  def test_generated_gem_executable_runs_the_requested_version_with_natalie
    skip 'requires a bootstrapped compiler' if File.binread(NAT_BINARY, 2) == '#!'

    Dir.mktmpdir do |home|
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      name = 'natalie_launcher_fixture'
      %w[1.0 2.0].each { |version| install_gem(home, name, version, "puts #{version.dump}", executable: true) }

      bindir = File.join(home, 'bin')
      _, stderr, status =
        Open3.capture3(
          env,
          File.join(ROOT, 'bin/gem'),
          'pristine',
          name,
          '--version',
          '1.0',
          '--only-executables',
          '--bindir',
          bindir,
        )
      assert status.success?, stderr

      launcher = File.join(bindir, name)
      assert_match(%r{\A\#!.*/bin/natalie\n}, File.open(launcher, &:gets))
      stdout, stderr, status = Open3.capture3(env, launcher, '_1.0_', 'hello world')
      assert status.success?, stderr
      assert_equal "1.0\nnatalie\n[\"hello world\"]\n", stdout
    end
  end

  def test_gemspec_loader_reports_compiler_errors
    Dir.mktmpdir do |dir|
      gemspec = File.join(dir, 'broken.gemspec')
      File.write(gemspec, 'def broken(')
      code = <<~'RUBY'
        require 'rubygems'
        require 'natalie/gemspec_loader'
        loader = Natalie::GemspecLoader.new(ARGV.fetch(0))
        def report_error(loader, path)
          loader.call(path)
        rescue Gem::InvalidSpecificationException => e
          puts e.message
        end
        report_error(loader, ARGV.fetch(1))
        def RbConfig.ruby = '/missing/natalie'
        report_error(loader, ARGV.fetch(1))
      RUBY
      stdout, stderr, status = run_cli('--disable-gems', '-e', code, '--', dir, gemspec)
      assert status.success?, stderr
      assert_includes stdout, "could not compile #{gemspec} (exit status 1)"
      assert_includes stdout, 'syntax error: unexpected end-of-input'
      assert_includes stdout, "could not start \"/missing/natalie\" to compile #{gemspec}"
    end
  end

  def test_precompiled_rubygems_honors_load_path_overrides
    skip 'requires the release RubyGems cache' unless File.file?(File.join(ROOT, 'build/rubygems-cache/manifest.json'))
    skip 'requires a bootstrapped compiler' if File.binread(NAT_BINARY, 2) == '#!'

    Dir.mktmpdir('natalie-precompiled-rubygems') do |dir|
      trace = File.join(dir, 'archive-trace')
      env = { 'GEM_HOME' => dir, 'GEM_PATH' => nil, 'NAT_VERBOSE' => '1', 'NAT_RUBYGEMS_CACHE_TRACE' => trace }
      code = <<~RUBY
        p require('rubygems')
        p require('rubygems')
        p require('pp')
        p Gem.loaded_specs.fetch('pp').default_gem?
        p defined?(NatalieRbConfigOverride)
      RUBY
      stdout, stderr, status = run_cli('-e', code, env:)
      assert status.success?, stderr
      assert_includes stderr, 'Reusing precompiled RubyGems'
      assert_equal "true\nfalse\ntrue\ntrue\nnil\n", stdout
      event, details = File.readlines(trace, chomp: true).last.split("\t", 2)
      assert_equal 'hit', event
      details = JSON.parse(details)
      assert_match(/rubygems-[0-9a-f]+\.a\z/, details.fetch('archive'))
      assert_operator details.fetch('feature_lookups'), :>, 0
      assert_operator details.fetch('recorded_resolutions'), :>, 0
      assert_operator details.fetch('validation_ms'), :>=, details.fetch('resolution_ms')

      File.write(File.join(dir, 'rbconfig.rb'), 'NatalieRbConfigOverride = true')
      stdout, stderr, status = run_cli('-I', dir, '-e', code, env:)
      assert status.success?, stderr
      refute_includes stderr, 'Reusing precompiled RubyGems'
      assert_equal "true\nfalse\ntrue\ntrue\n\"constant\"\n", stdout
      event, details = File.readlines(trace, chomp: true).last.split("\t", 2)
      assert_equal 'miss: feature lookup changed ("rbconfig")', event
      assert_equal File.realpath(File.join(dir, 'rbconfig.rb')), File.realpath(JSON.parse(details).fetch('actual'))

      install_gem(dir, 'pp', '99.0', 'class PP; end')
      code = "require 'rubygems'; require 'pp'; puts Gem.loaded_specs.fetch('pp').version"
      stdout, stderr, status = run_cli('-e', code, env:)
      assert status.success?, stderr
      assert_includes File.readlines(trace, chomp: true), 'miss: gem resolution changed ("pp")'
      assert_equal "99.0\n", stdout
    end
  end

  def test_standalone_logger_runs_after_its_source_is_removed
    Dir.mktmpdir('natalie-standalone-logger') do |dir|
      sources = File.join(dir, 'lib')
      FileUtils.cp_r(File.join(Natalie::BundledGems::DIR, 'gems/logger-1.7.0/lib'), sources)
      executable = File.join(dir, 'app')
      code = "require 'logger'; Logger.new($stdout).info('standalone logger')"
      _, stderr, status = run_cli('-I', sources, '-c', executable, '-e', code)
      assert status.success?, stderr
      FileUtils.remove_entry(sources)
      stdout, stderr, status = Open3.capture3(executable, chdir: dir)
      assert status.success?, stderr
      assert_match(/INFO -- : standalone logger$/, stdout)
      assert_empty stderr
    end
  end

  def test_bundler_reads_local_yaml_settings
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, 'Gemfile'), '')
      Dir.mkdir(File.join(dir, '.bundle'))
      File.write(File.join(dir, '.bundle/config'), %Q(---\nBUNDLE_JOBS: "7"\n))
      env = { 'BUNDLE_GEMFILE' => nil, 'BUNDLE_APP_CONFIG' => nil, 'BUNDLE_IGNORE_CONFIG' => nil }
      stdout, stderr, status = Open3.capture3(env, File.join(ROOT, 'bin/bundle'), 'config', 'get', 'jobs', chdir: dir)
      assert status.success?, stderr
      assert_includes stdout, '7'
    end
  end

  def test_bundler_setup_resolves_once_at_compile_time
    Dir.mktmpdir do |dir|
      home = File.join(dir, 'home')
      gemfile = File.join(dir, 'Gemfile')
      executable = File.join(dir, 'app')
      env = {
        'GEM_HOME' => home,
        'GEM_PATH' => gem_path(home),
        'BUNDLE_GEMFILE' => gemfile,
        'BUNDLE_LOCKFILE' => nil,
        'BUNDLE_FROZEN' => 'true',
        'BUNDLE_PATH__SYSTEM' => 'true',
      }
      %w[1.0 1.1].each do |version|
        install_gem(home, 'subdemo', version, "puts 'subdemo-#{version}'")
        install_gem(home, 'pkgdemo', version, "require 'subdemo'; puts 'pkgdemo-#{version}'", dependency: 'subdemo')
      end
      install_gem(home, 'outsider', '1.0', "puts 'unexpected'")
      File.write(gemfile, <<~GEMFILE)
        source 'https://rubygems.org'
        gem 'pkgdemo'
        File.open('evals', 'a') { |f| f.puts 'evaluated' }
      GEMFILE
      File.write("#{gemfile}.lock", <<~LOCK)
        GEM
          remote: https://rubygems.org/
          specs:
            pkgdemo (1.0)
              subdemo (~> 1.0)
            subdemo (1.0)

        PLATFORMS
          ruby

        DEPENDENCIES
          pkgdemo
      LOCK
      code = <<~'RUBY'
        p require('bundler/setup')
        p require('bundler/setup')
        puts Gem.loaded_specs.fetch('pkgdemo').version
        require 'pkgdemo'
        begin
          require 'outsider'
        rescue LoadError
          puts 'isolated'
        end
      RUBY
      _, stderr, status = run_cli('-c', executable, '-e', code, env:, chdir: dir)
      assert status.success?, stderr
      assert_equal "evaluated\n", File.read(File.join(dir, 'evals'))
      FileUtils.remove_entry(home)
      File.unlink(gemfile, "#{gemfile}.lock")
      2.times do
        stdout, stderr, status = Open3.capture3(env.merge('PATH' => ''), executable, chdir: dir)
        assert status.success?, stderr
        assert_equal "true\nfalse\n1.0\nsubdemo-1.0\npkgdemo-1.0\nisolated\n", stdout
      end
    end
  end

  def test_bundler_setup_reports_gemfile_errors_at_compile_time
    Dir.mktmpdir do |dir|
      gemfile = File.join(dir, 'Gemfile')
      File.write(gemfile, "raise 'invalid project configuration'")
      env = { 'GEM_HOME' => dir, 'GEM_PATH' => gem_path(dir), 'BUNDLE_GEMFILE' => gemfile, 'BUNDLE_LOCKFILE' => nil }
      executable = File.join(dir, 'app')
      _, stderr, status = run_cli('-c', executable, '-e', "require 'bundler/setup'", env:, chdir: dir)
      refute status.success?
      assert_includes stderr, 'invalid project configuration'
      refute_path_exists executable
    end
  end

  def test_standard_libraries_are_shipped_as_default_gems
    Dir.mktmpdir('natalie-default-gems') do |home|
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      code = <<~RUBY
        require 'rubygems'
        p Gem::Specification.find_by_name('json').default_gem?
        p Gem.find_default_spec('strscan/strscan').name
        p Gem.find_default_spec('uri/version').name
        p Gem.find_default_spec('open3/version').name
        p Gem.loaded_specs.values_at('json', 'strscan', 'uri')
        p require('json/version')
        p require('json')
        p require('json/ext/parser')
        p JSON.parse('{"ok":true}')
        p gem('strscan')
        p require('strscan')
        p require('strscan.so')
        p StringScanner.new('12px').scan_integer
        p require('uri/version')
        p gem('uri')
        p require('uri')
        p URI.parse('https://example.org/path').host
        p URI::VERSION == Gem.loaded_specs.fetch('uri').version.to_s
        require 'ruby2_keywords'
        require 'open3'
        p Open3::VERSION == Gem.loaded_specs.fetch('open3').version.to_s
        p Gem.loaded_specs.values_at('json', 'strscan', 'uri', 'ruby2_keywords', 'open3').map(&:default_gem?)
        require 'erb'
        erb = Gem.loaded_specs.fetch('erb')
        p [erb.default_gem?, erb.version.to_s == ERB::VERSION, Gem.find_default_spec('erb/util').name]
        p ERB.new('<%= value %>').src.include?('value')
      RUBY
      stdout, stderr, status = run_cli('-e', code, env:)
      assert status.success?, stderr
      assert_equal "true\n\"strscan\"\n\"uri\"\n\"open3\"\n[nil, nil, nil]\ntrue\ntrue\nfalse\n" \
                     "{\"ok\" => true}\ntrue\ntrue\nfalse\n12\ntrue\nfalse\ntrue\n\"example.org\"\ntrue\ntrue\n[true, true, true, true, true]\n" \
                     "[true, true, \"erb\"]\ntrue\n",
                   stdout
    end
  end

  def test_default_gems_honor_installed_versions_and_explicit_load_paths
    Dir.mktmpdir('natalie-default-gems') do |dir|
      home = File.join(dir, 'home')
      install_gem(home, 'json', '99.0', 'JSON_FROM_INSTALLED_GEM = true')
      override = File.join(dir, 'override')
      FileUtils.mkdir_p(override)
      File.write(File.join(override, 'strscan.rb'), 'STRSCAN_FROM_LOAD_PATH = true')
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      code = <<~RUBY
        require 'json'
        require 'strscan'
        p [JSON_FROM_INSTALLED_GEM, STRSCAN_FROM_LOAD_PATH]
        p [Gem.loaded_specs.fetch('json').version.to_s, Gem.loaded_specs.key?('strscan')]
        begin
          require 'json/ext/parser'
        rescue LoadError
          p :missing_from_installed_version
        end
      RUBY
      binary = File.join(dir, 'program')
      _, stderr, status = run_cli('-I', override, '-c', binary, '-e', code, env:)
      assert status.success?, stderr
      FileUtils.rm_r(home)
      stdout, stderr, status = Open3.capture3(env, binary)
      assert status.success?, stderr
      assert_equal "[true, true]\n[\"99.0\", false]\n:missing_from_installed_version\n", stdout
    end
  end

  def test_shipped_libraries_are_still_available_with_gems_disabled
    code = <<~RUBY
      require 'json'
      require 'strscan'
      require 'uri'
      require 'ruby2_keywords'
      p [JSON.generate(JSON.parse('[1]')), StringScanner.new('abc').scan(/a/), URI.parse('https://example.org').scheme, defined?(Gem)]
    RUBY
    stdout, stderr, status = run_cli('--disable-gems', '-e', code)
    assert status.success?, stderr
    assert_equal "[\"[1]\", \"a\", \"https\", nil]\n", stdout
  end

  def test_bundled_mutex_m_forwards_constructor_keywords
    Dir.mktmpdir('natalie-mutex-m') do |home|
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      code = <<~RUBY
        require 'mutex_m'

        class Parent
          attr_reader :value

          def initialize(value:)
            @value = value
          end
        end

        class Child < Parent
          include Mutex_m
        end

        object = Child.new(value: 42)
        spec = Gem.loaded_specs.fetch('mutex_m')
        p [spec.version.to_s, spec.default_gem?, object.synchronize { object.value }, object.locked?]
      RUBY
      stdout, stderr, status = run_cli('-e', code, env:)
      assert status.success?, stderr
      assert_equal "[\"0.3.0\", false, 42, false]\n", stdout
    end
  end

  def test_prime_and_csv_activate_the_bundled_gems
    Dir.mktmpdir('natalie-prime-csv') do |home|
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      code = <<~'RUBY'
        require 'prime'
        require 'csv'
        p Gem.loaded_specs.fetch('forwardable').default_gem?
        p Gem.loaded_specs.values_at('prime', 'csv').map { |spec| [spec.version.to_s, spec.default_gem?] }
        p Prime.each(10).to_a
        p CSV.parse("name,count\napples,2\n", headers: true).first['name']
      RUBY
      stdout, stderr, status = run_cli('-e', code, env:)
      assert status.success?, stderr
      assert_equal "true\n[[\"0.1.4\", false], [\"3.4.0\", false]]\n[2, 3, 5, 7]\n\"apples\"\n", stdout
    end
  end

  def test_open_uri_uses_default_stringio_and_date
    Dir.mktmpdir('natalie-open-uri') do |home|
      TCPServer.open('127.0.0.1', 0) do |server|
        responder =
          Thread.new do
            client = server.accept
            begin
              while (line = client.gets) && line != "\r\n"
              end
              client.write(
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nLast-Modified: Thu, 29 Feb 2024 12:00:00 GMT\r\n" \
                  "Connection: close\r\n\r\nok",
              )
            ensure
              client.close
            end
          end
        begin
          code = <<~'RUBY'
            require 'open-uri'
            p Gem.loaded_specs.values_at('date', 'stringio', 'time', 'open-uri').map(&:default_gem?)
            p DateTime.iso8601('2024-02-29T12:30:45+01:00').iso8601
            p Time.parse('2024-02-29 12:00:00 UTC').iso8601
            URI.open(ARGV.fetch(0), proxy: nil) do |stream|
              p [stream.class, stream.read, stream.last_modified.utc.iso8601]
            end
          RUBY
          url = "http://127.0.0.1:#{server.addr[1]}/"
          env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
          stdout, stderr, status = run_cli('-e', code, url, env:)
          assert status.success?, stderr
          assert_equal "[true, true, true, true]\n\"2024-02-29T12:30:45+01:00\"\n\"2024-02-29T12:00:00Z\"\n" \
                         "[StringIO, \"ok\", \"2024-02-29T12:00:00Z\"]\n",
                       stdout
        ensure
          responder.kill
          responder.join
        end
      end
    end
  end

  def test_precompiled_gem_respects_load_path_and_prunes_old_abis
    skip 'Gem precompilation requires the self-hosted compiler' if File.binread(NAT_BINARY, 2) == '#!'

    Dir.mktmpdir('natalie-gem-cache') do |dir|
      home = File.join(dir, 'repository')
      feature = 'natalie_rg_cached'
      install_gem(home, 'cached_dependency', '1.0', 'CachedDependency = :original')
      install_gem(home, feature, '1.0', <<~RUBY)
        require 'cached_dependency'
        module NatalieRGCached
          autoload :Value, '#{feature}/value'
        end
      RUBY
      gem_dir = File.join(home, 'gems', "#{feature}-1.0")
      FileUtils.mkdir_p(File.join(gem_dir, 'lib', feature))
      File.write(File.join(gem_dir, 'lib', feature, 'value.rb'), 'NatalieRGCached::Value = CachedDependency')

      platform, stderr, status = run_cli('-e', 'puts RUBY_PLATFORM')
      assert status.success?, stderr
      target = File.join(home, 'natalie', platform.strip)
      older, previous = %w[a b].map { |digit| File.join(target, "v1-#{digit * 64}") }
      FileUtils.mkdir_p([older, previous])
      File.utime(Time.at(1), Time.at(1), older)
      File.utime(Time.at(2), Time.at(2), previous)

      env = { 'GEM_HOME' => File.join(dir, 'primary'), 'GEM_PATH' => gem_path(home) }
      code = "require '#{feature}'; p NatalieRGCached::Value"
      _, stderr, status = run_cli("--precompile-gem=#{gem_dir}", '-e', code, env:)
      assert status.success?, stderr
      assert_equal 1, Dir.glob(File.join(target, '*', "#{feature}-1.0", 'manifest.json')).size
      refute File.exist?(older)
      assert File.directory?(previous)

      env['NAT_VERBOSE'] = '1'
      build_dir = "--build-dir=#{File.join(dir, 'build')}"
      stdout, stderr, status = run_cli(build_dir, '--build-quietly', '-e', code, env:)
      assert status.success?, stderr
      assert_equal ":original\n", stdout
      assert_match(%r{Reusing gem object for .*/lib/#{feature}\.rb}, stderr)

      override = File.join(dir, 'override')
      FileUtils.mkdir_p(File.join(override, feature))
      File.write(File.join(override, feature, 'value.rb'), 'NatalieRGCached::Value = :override')
      stdout, stderr, status = run_cli(build_dir, '--build-quietly', '-I', override, '-e', code, env:)
      assert status.success?, stderr
      assert_equal ":override\n", stdout
      refute_match(%r{Reusing gem object for .*/lib/#{feature}\.rb}, stderr)
    end
  end

  def test_compiled_gems_run_without_the_gem_repository
    Dir.mktmpdir('natalie-rubygems') do |dir|
      home = File.join(dir, 'gem home')
      install_gem(home, 'natalie_rg_dependency', '1.0', 'NatalieRGDependency = :dependency')
      install_gem(home, 'natalie_rg_dependency', '1.1', 'NatalieRGDependency = :newer_dependency')
      [1, 2].each do |version|
        install_gem(home, 'natalie_rg_fixture', "#{version}.0", <<~RUBY, dependency: 'natalie_rg_dependency')
          require 'natalie_rg_dependency'
          module NatalieRGFixture
            VERSION = #{version}
            autoload :Value, 'natalie_rg_fixture/value'
          end
        RUBY
        path = File.join(home, "gems/natalie_rg_fixture-#{version}.0/lib/natalie_rg_fixture")
        FileUtils.mkdir_p(path)
        File.write(File.join(path, 'value.rb'), 'NatalieRGFixture::Value = NatalieRGDependency')
      end

      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path(home) }
      host_compiler = File.binread(NAT_BINARY, 2) == '#!'
      unless host_compiler
        tools = File.join(dir, 'tools')
        FileUtils.mkdir_p(tools)
        File.write(File.join(tools, 'ruby'), "#!/bin/sh\nexit 99\n")
        File.chmod(0o755, File.join(tools, 'ruby'))
        env['PATH'] = [tools, ENV.fetch('PATH')].join(File::PATH_SEPARATOR)
        env['NAT_GEM_RUBY'] = File.join(tools, 'ruby')
      end
      binary = File.join(dir, 'program')
      code = <<~RUBY
        p defined?(Gem)
        p gem('natalie_rg_fixture', '~> 1.0')
        p require('natalie_rg_fixture')
        p require('natalie_rg_fixture.rb')
        p [NatalieRGFixture::VERSION, NatalieRGFixture::Value]
        p Gem.loaded_specs.fetch('natalie_rg_fixture').version.to_s
        p Gem.loaded_specs.fetch('natalie_rg_dependency').version.to_s
        spec = Gem.loaded_specs.fetch('natalie_rg_fixture')
        p spec.metadata.values_at('engine', 'file')
        Gem.clear_paths
        p Gem::Specification.load(spec.loaded_from).equal?(spec)
      RUBY
      _, stderr, status = run_cli('-c', binary, '-e', code, env:)
      assert status.success?, stderr
      assert_empty stderr
      FileUtils.rm_r(home)

      stdout, stderr, status = Open3.capture3({ 'GEM_HOME' => home, 'GEM_PATH' => home }, binary)
      assert status.success?, stderr
      assert_empty stderr
      engine = host_compiler ? RUBY_ENGINE : 'natalie'
      assert_equal(
        "nil\ntrue\ntrue\nfalse\n[1, :newer_dependency]\n\"1.0\"\n\"1.1\"\n" \
          "[#{engine.inspect}, \"natalie_rg_fixture-1.0.gemspec\"]\ntrue\n",
        stdout,
      )
    end
  end

  private

  # Keep the shipped dependencies available so unrelated fixture gems don't
  # invalidate the RubyGems archive. Stage 0 also needs the host Ruby's gems.
  def gem_path(home)
    paths = [home, Natalie::BundledGems::DIR]
    paths.concat(Gem.path) if File.binread(NAT_BINARY, 2) == '#!'
    paths.join(File::PATH_SEPARATOR)
  end

  def install_gem(home, name, version, source, dependency: nil, executable: false)
    spec = Gem::Specification.new(name, version)
    spec.add_runtime_dependency(dependency, '~> 1.0') if dependency
    dir = File.join(home, 'gems', spec.full_name, 'lib')
    FileUtils.mkdir_p(dir)
    File.write(File.join(dir, "#{name}.rb"), source)
    if executable
      spec.executables = [name]
      bin = File.join(home, 'gems', spec.full_name, spec.bindir)
      FileUtils.mkdir_p(bin)
      File.write(File.join(bin, name), <<~RUBY)
        #!/usr/bin/env ruby
        require #{name.dump}
        puts RUBY_ENGINE
        p ARGV
      RUBY
    end
    dir = File.join(home, 'specifications')
    FileUtils.mkdir_p(dir)
    code =
      spec
        .to_ruby_for_cache
        .sub("Gem::Specification.new do |s|\n") do |line|
          line + "  s.metadata = { 'engine' => RUBY_ENGINE, 'file' => File.basename(__FILE__) }\n"
        end
    File.write(File.join(dir, "#{spec.full_name}.gemspec"), code)
  end
end
