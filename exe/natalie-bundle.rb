#!/usr/bin/env ruby
# frozen_string_literal: true

# Exit cleanly from an early interrupt
Signal.trap('INT') do
  Bundler.ui.debug("\n#{caller.join("\n")}") if defined?(Bundler)
  exit 1
end

require 'bundler'
require 'bundler/friendly_errors'
require 'natalie/gemspec_loader'
require 'tmpdir'
require_relative 'natalie-gem-precompile'

Dir.mktmpdir('natalie-bundle-') do |cache|
  unless Binding.const_defined?(:EVAL_COMPILER, false)
    ENV['NAT_EVAL_DIRECTORY'] = cache
    require 'natalie/runtime_eval'
  end
  Gem.natalie_gemspec_loader = Natalie::GemspecLoader.new(cache)
  Gem::Specification.reset

  if ARGV.first == '--natalie-resolve'
    output = ARGV.fetch(1)
    ARGV.clear
    if Bundler::SharedHelpers.in_bundle?
      Bundler.setup
      specs =
        Bundler.definition.specs.map do |spec|
          [spec.name, spec.version.to_s, spec.loaded_from, spec.to_ruby, spec.load_paths, spec.default_gem?]
        end
    end
    File.binwrite(output, Marshal.dump(specs))
    next
  end

  Bundler.with_friendly_errors do
    require 'bundler/cli'

    # Load the serializer before Bundler's download workers verify gem packages.
    Gem.load_yaml

    # Allow any command to use --help flag to show help for that command
    help_flags = %w[--help -h]
    help_flag_used = ARGV.any? { |a| help_flags.include? a }
    args = help_flag_used ? Bundler::CLI.reformatted_help_args(ARGV) : ARGV

    Bundler::CLI.start(args, debug: true)
  end
end
