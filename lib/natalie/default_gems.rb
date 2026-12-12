module Natalie
  module DefaultGems
    ROOT = File.expand_path('../../build/stdlib', __dir__)
    LIB_DIR = File.join(ROOT, 'lib').freeze
    SPEC_DIR = File.join(ROOT, 'specifications/default').freeze
    SUFFIXES = ['', '.rb', '.natext'].freeze

    def self.find_feature(name)
      SUFFIXES.each do |suffix|
        path = File.join(LIB_DIR, name + suffix)
        return path if File.file?(path)
      end
      nil
    end

    def self.register(entries)
      @specs =
        entries.map do |file, spec|
          spec.loaded_from = File.join(SPEC_DIR, file)
          Gem.register_default_spec(spec)
          spec
        end
    end

    def self.specs
      @specs || []
    end

    module RubyGems
      def default_specifications_dir
        SPEC_DIR
      end
    end
  end
end
