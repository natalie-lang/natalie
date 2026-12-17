require 'rubygems/gem_runner'
require 'rubygems/natalie_commands'
require 'natalie/gemspec_loader'
require 'tmpdir'
require_relative 'natalie-gem-precompile'

Gem::CommandManager.prepend(Gem::NatalieCommands)
Dir.mktmpdir('natalie-gemspecs-') do |cache|
  Gem.natalie_gemspec_loader = Natalie::GemspecLoader.new(cache)
  Gem::Specification.reset
  Gem::GemRunner.new.run(ARGV.dup)
end
