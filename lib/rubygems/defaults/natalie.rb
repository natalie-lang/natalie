# frozen_string_literal: true

require 'natalie/gem_extensions'
require 'natalie/bundled_gems'
require 'natalie/default_gems'

module Gem
  singleton_class.prepend(Natalie::DefaultGems::RubyGems)

  class << self
    attr_accessor :natalie_gemspec_loader
  end

  def self.default_dir
    File.expand_path('../../../.gem', __dir__)
  end

  def self.default_path
    [default_dir, Natalie::BundledGems::DIR]
  end

  def self.suffixes
    Natalie::DefaultGems::SUFFIXES
  end

  def self.activate_natalie_spec(name)
    LOADED_SPECS_MUTEX.synchronize do
      return false if loaded_specs.key?(name)

      entries = yield
      known =
        Specification.specification_record.all.reject do |candidate|
          entries.any? { |path, spec| candidate.name == spec.name && candidate.loaded_from != path }
        end
      entries.each do |path, spec|
        spec.loaded_from = path
        existing = known.find { |candidate| candidate.loaded_from == path }
        # The compiler has already checked native extensions. The executable
        # can run after the installation and its build marker are removed.
        (existing || spec).ignored = false
        known << spec unless existing
      end
      Specification.all = known
      Specification.find_by_name(name).activate
    end
  end
end

require_relative '../../../build/stdlib/default_specs'
