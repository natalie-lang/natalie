require 'fileutils'
require_relative '../support/runtime_test_helper'

class RubyGemsTest < Minitest::Test
  include RuntimeTestHelper

  def test_precompiled_gem_respects_load_path_and_prunes_old_abis
    skip 'Gem precompilation requires the self-hosted compiler' if File.binread(NAT_BINARY, 2) == '#!'

    Dir.mktmpdir('natalie-gem-cache') do |dir|
      home = File.join(dir, 'repository')
      feature = 'natalie_rg_cached'
      install_gem(home, feature, '1.0', <<~RUBY)
        module NatalieRGCached
          autoload :Value, '#{feature}/value'
        end
      RUBY
      gem_dir = File.join(home, 'gems', "#{feature}-1.0")
      FileUtils.mkdir_p(File.join(gem_dir, 'lib', feature))
      File.write(File.join(gem_dir, 'lib', feature, 'value.rb'), 'NatalieRGCached::Value = :original')

      platform, stderr, status = run_cli('-e', 'puts RUBY_PLATFORM')
      assert status.success?, stderr
      target = File.join(home, 'natalie', platform.strip)
      older, previous = %w[a b].map { |digit| File.join(target, "v1-#{digit * 64}") }
      FileUtils.mkdir_p([older, previous])
      File.utime(Time.at(1), Time.at(1), older)
      File.utime(Time.at(2), Time.at(2), previous)

      env = { 'GEM_HOME' => File.join(dir, 'primary'), 'GEM_PATH' => home }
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

      # Keep the host Ruby's gems available when testing with the stage 0 compiler.
      gem_path = ([home] + Gem.path).join(File::PATH_SEPARATOR)
      env = { 'GEM_HOME' => home, 'GEM_PATH' => gem_path }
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

  def install_gem(home, name, version, source, dependency: nil)
    spec = Gem::Specification.new(name, version)
    spec.add_runtime_dependency(dependency, '~> 1.0') if dependency
    dir = File.join(home, 'gems', spec.full_name, 'lib')
    FileUtils.mkdir_p(dir)
    File.write(File.join(dir, "#{name}.rb"), source)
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
