require 'digest'
require 'ffi'
require_relative 'compiler/native_build'

module Natalie
  class GemspecLoader
    def initialize(cache)
      @cache = cache
      @libraries = []
    end

    # The library cache is keyed by path, so changed source needs a new path.
    def validate(source)
      path = File.join(@cache, "#{Digest::SHA256.hexdigest(source)}.gemspec")
      File.binwrite(path, source)
      unless call(path).is_a?(Gem::Specification)
        raise Gem::InvalidSpecificationException, 'expected a Gem::Specification'
      end
    end

    def call(path)
      name = "gemspec_#{Digest::SHA256.hexdigest(path)}"
      library_path = File.join(@cache, "#{name}.#{RbConfig::CONFIG.fetch('SOEXT')}")
      unless File.file?(library_path)
        unless system(RbConfig.ruby, '--disable-gems', '--compilation-type=shared-object', '-c', library_path, path)
          raise Gem::InvalidSpecificationException, "could not compile #{path}"
        end
      end

      initializer = :"nat_init_#{Compiler::NativeBuild.object_name(library_path)}"
      library = Module.new
      library.extend(FFI::Library)
      library.ffi_lib(library_path)
      library.attach_function(initializer, %i[pointer pointer pointer], :int)
      # Methods or constants defined by a gemspec can outlive its initializer.
      @libraries << library
      outcome = FFI::Pointer.new_value
      status = library.public_send(initializer, FFI::Pointer.from_env, Gem::Specification.to_ptr, outcome)
      result = outcome.to_obj
      raise result unless status.zero?

      result
    end
  end
end
