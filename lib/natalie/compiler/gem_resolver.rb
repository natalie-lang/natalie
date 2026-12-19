require 'fileutils'
require 'tempfile'
require 'tmpdir'
require_relative '../bundled_gems'
require_relative '../default_gems'

module Natalie
  class Compiler
    class GemResolver
      ROOT = Layout::ROOT
      RUBYGEMS_LIB = File.join(Layout::BUILD_DIR, 'rubygems/lib').freeze

      def initialize(resolution_log: nil, bundle_cache: {})
        @bundle_cache = bundle_cache
        @resolution_log = resolution_log
        home = ENV['GEM_HOME']
        home = Layout.default_gem_home if home.nil? || home.empty?
        @gem_home = File.expand_path(home)
        @gem_path = ENV.fetch('GEM_PATH') { [@gem_home, BundledGems::DIR].join(File::PATH_SEPARATOR) }
        @has_default_specs = File.directory?(DefaultGems::SPEC_DIR)
        @has_specs =
          @gem_path
            .split(File::PATH_SEPARATOR)
            .push(@gem_home)
            .any? { |dir| !Dir.glob(File.join(dir, 'specifications', '*.gemspec')).empty? }
        @locked = {}
        @results = {}
      end

      def resolve(operation, name, *requirements)
        if @has_specs || (@has_default_specs && (operation == 'gem' || DefaultGems.find_feature(name)))
          result =
            @results.fetch([operation, name, requirements]) do |key|
              args = [operation, name, (@locked.size * 2).to_s, *@locked.to_a.flatten, *requirements]
              result = block_given? ? yield(args) : run_resolver(args)
              result&.fetch(2)&.each { |gem_name, version, _, _| @locked[gem_name] = version }
              @results[key] = result
            end
        end
        @resolution_log&.push([operation, name, requirements, result])
        result
      end

      # Run the shipped Bundler, never the host Ruby's active bundle. The helper
      # owns the Gemfile evaluation and returns only the selected specifications.
      def resolve_bundle
        # Replay and a subsequent rebuild must evaluate a dynamic Gemfile only once.
        specs = @bundle_cache.fetch(:specs) { @bundle_cache[:specs] = run_bundler }
        specs&.each do |name, version, *_|
          if @locked.key?(name) && @locked[name] != version
            raise CompileError, "Already selected #{name} #{@locked[name]} before bundler/setup requested #{version}"
          end
          @locked[name] = version
        end
        @resolution_log&.push(['bundle', 'bundler/setup', [], specs])
        specs
      end

      def replay(resolutions)
        locked, results = @locked.dup, @results.dup
        requests = []
        mismatch = nil
        # Build later requests with the locks that the earlier resolutions
        # produced. Keep those locks and results only if replay verifies them.
        resolutions.each do |operation, name, requirements, expected|
          predicted =
            if operation == 'bundle'
              resolve_bundle
            else
              resolve(operation, name, *requirements) do |args|
                requests << [args, expected]
                expected
              end
            end
          next if predicted == expected

          mismatch = name
          break
        end
        mismatch = replay_requests(requests) || mismatch unless requests.empty?
        matched = mismatch.nil?
        yield mismatch if mismatch && block_given?
        matched
      rescue CompileError
        false
      ensure
        @locked, @results = locked, results unless matched
      end

      def close
        FileUtils.rm_rf(@gemspec_cache) if @gemspec_cache
      end

      private

      def run_bundler
        helper = File.join(ROOT, Layout::PREFIX ? 'bin' : 'build', 'natalie-bundle')
        Tempfile.create('natalie-bundle') do |output|
          unless system(resolver_env, helper, '--natalie-resolve', output.path)
            raise CompileError, "Bundler could not resolve the bundle using #{helper.inspect}"
          end
          Marshal.load(File.binread(output.path))
        end
      end

      def replay_requests(requests)
        Tempfile.create('natalie-gem-replay') do |input|
          File.binwrite(input.path, Marshal.dump(requests))
          run_resolver(['replay', input.path])
        end
      end

      def resolver_env
        env = {
          'GEM_HOME' => @gem_home,
          'GEM_PATH' => @gem_path,
          'RUBYOPT' => nil,
          'RUBYLIB' => nil,
          'BUNDLER_SETUP' => nil,
        }
        env['NAT_INSTALL_PREFIX'] = Layout::PREFIX if Layout::PREFIX
        env
      end

      def run_resolver(args)
        command =
          if RUBY_ENGINE == 'natalie'
            @gemspec_cache ||= Dir.mktmpdir
            [File.join(Layout::BUILD_DIR, 'natalie-gem-resolve'), @gemspec_cache]
          else
            [RbConfig.ruby, '--disable-gems', "-I#{ROOT}/ext/rubygems/lib", "#{ROOT}/exe/natalie-gem-resolve", '']
          end
        Tempfile.create('natalie-gem') do |output|
          unless system(resolver_env, *command, output.path, *args)
            description = args.first == 'replay' ? 'the archive dependencies' : args[1].inspect
            raise CompileError, "RubyGems could not resolve #{description} using #{command.first.inspect}"
          end

          Marshal.load(File.binread(output.path))
        end
      end
    end
  end
end
