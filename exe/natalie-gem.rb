require 'rubygems/gem_runner'
require 'rubygems/natalie_commands'
require 'natalie/gemspec_loader'
require 'tmpdir'
require_relative 'natalie-gem-precompile'

Gem::CommandManager.prepend(Gem::NatalieCommands)
Dir.mktmpdir('natalie-gemspecs-') do |cache|
  unless Binding.const_defined?(:EVAL_COMPILER, false)
    ENV['NAT_EVAL_DIRECTORY'] = cache
    require 'natalie/runtime_eval'
  end
  Gem.natalie_gemspec_loader = Natalie::GemspecLoader.new(cache)
  Gem::Specification.reset
  Gem::GemRunner.new.run(ARGV.dup)
end
