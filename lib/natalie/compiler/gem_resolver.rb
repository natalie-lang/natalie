require 'fileutils'
require 'tempfile'
require 'tmpdir'
require_relative '../bundled_gems'
require_relative '../default_gems'

module Natalie
  class Compiler
    class GemResolver
      ROOT = File.expand_path('../../..', __dir__)
      RUBYGEMS_LIB = File.join(ROOT, 'build/rubygems/lib').freeze

      def initialize(resolution_log: nil)
        @resolution_log = resolution_log
        home = ENV['GEM_HOME']
        home = File.join(ROOT, '.gem') if home.nil? || home.empty?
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
              @results[key] = resolve_with_rubygems(operation, name, requirements)
            end
        end
        @resolution_log&.push([operation, name, requirements, result])
        result
      end

      def replay(resolutions)
        locked, results = @locked.dup, @results.dup
        matched =
          resolutions.all? do |operation, name, requirements, expected|
            next true if resolve(operation, name, *requirements) == expected

            yield name if block_given?
            false
          end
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

      def resolve_with_rubygems(operation, name, requirements)
        env = {
          'GEM_HOME' => @gem_home,
          'GEM_PATH' => @gem_path,
          'RUBYOPT' => nil,
          'RUBYLIB' => nil,
          'BUNDLER_SETUP' => nil,
        }
        command =
          if RUBY_ENGINE == 'natalie'
            @gemspec_cache ||= Dir.mktmpdir
            [File.join(ROOT, 'build/natalie-gem-resolve'), @gemspec_cache]
          else
            [RbConfig.ruby, '--disable-gems', "-I#{ROOT}/ext/rubygems/lib", "#{ROOT}/exe/natalie-gem-resolve", '']
          end
        Tempfile.create('natalie-gem') do |output|
          args = [output.path, operation, name, (@locked.size * 2).to_s, *@locked.to_a.flatten, *requirements]
          unless system(env, *command, *args)
            raise CompileError, "RubyGems could not resolve #{name.inspect} using #{command.first.inspect}"
          end

          result = Marshal.load(File.binread(output.path))
          result&.fetch(2)&.each { |gem_name, version, _, _| @locked[gem_name] = version }
          result
        end
      end
    end
  end
end
