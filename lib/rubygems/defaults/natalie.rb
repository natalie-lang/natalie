# frozen_string_literal: true

module Gem
  class << self
    attr_accessor :natalie_gemspec_loader
  end

  def self.default_dir
    File.expand_path('../../../.gem', __dir__)
  end

  def self.default_path
    [default_dir]
  end

  def self.__natalie_activate(name)
    LOADED_SPECS_MUTEX.synchronize do
      return false if loaded_specs.key?(name)

      known = Specification.specification_record.all.dup
      yield.each do |path, spec|
        spec.loaded_from = path
        known << spec unless known.include?(spec)
      end
      Specification.all = known
      Specification.find_by_name(name).activate
    end
  end
end
