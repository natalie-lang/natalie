# frozen_string_literal: true

require 'rubygems'
require 'natalie/gemspec_loader'
require 'fileutils'
require 'tmpdir'

unless Gem.natalie_gemspec_loader
  cache = Dir.mktmpdir('natalie-gemspecs-')
  at_exit { FileUtils.remove_entry(cache) }
  Gem.natalie_gemspec_loader = Natalie::GemspecLoader.new(cache)
  Gem::Specification.reset
end
