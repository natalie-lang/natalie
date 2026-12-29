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
    Natalie::Layout.default_gem_home
  end

  def self.default_path
    [default_dir, Natalie::BundledGems::DIR]
  end

  def self.suffixes
    Natalie::DefaultGems::SUFFIXES
  end

  # Bundler already validated these versions and their dependencies at build
  # time. Register them without searching the target machine's gem directories.
  def self.activate_natalie_bundle(specs)
    LOADED_SPECS_MUTEX.synchronize do
      selected = specs.to_h { |spec| [spec.name, spec] }
      defaults = Specification.specification_record.all.reject { |spec| selected.key?(spec.name) }
      specs.each do |spec|
        spec.ignored = false
        spec.activated = true
        loaded_specs[spec.name] = spec
      end
      Specification.all = defaults + specs
    end
  end

  def self.activate_natalie_spec(name)
    return false if loaded_specs.key?(name)

    entries = yield
    # Loading a gemspec can activate another gem. Resolve it before taking
    # the non-reentrant activation lock when the live index matches.
    if natalie_gemspec_loader &&
         entries.all? { |path, spec|
           stubs = Specification.stubs_for(spec.name)
           stubs.size == 1 && stubs.first.loaded_from == path
         }
      spec = Specification.find_by_name(name)
      return LOADED_SPECS_MUTEX.synchronize { spec.activate }
    end

    LOADED_SPECS_MUTEX.synchronize do
      return false if loaded_specs.key?(name)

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
