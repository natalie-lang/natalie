require 'digest'
require 'ffi'
require 'tempfile'
require_relative 'compiler/native_build'
require_relative 'default_gems'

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
      # RubyGems can rediscover the shipped specs after Specification.reset.
      # A user installation of the same name and version has a different path.
      if File.dirname(path) == DefaultGems::SPEC_DIR
        spec = DefaultGems.specs.find { |candidate| candidate.loaded_from == path }
        return spec if spec
      end

      name = "gemspec_#{Digest::SHA256.hexdigest(path)}"
      library_path = File.join(@cache, "#{name}.#{RbConfig::CONFIG.fetch('SOEXT')}")
      compile(path, library_path) unless File.file?(library_path)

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

    private

    def compile(path, library_path)
      Tempfile.create('gemspec-compiler', @cache) do |diagnostics|
        command = [RbConfig.ruby, '--disable-gems', '--compilation-type=shared-object', '-c', library_path, path]
        begin
          pid = Process.spawn(*command, err: diagnostics)
        rescue SystemCallError => error
          raise Gem::InvalidSpecificationException,
                "could not start #{command.first.inspect} to compile #{path}: #{error.message}"
        end
        _, status = Process.wait2(pid)
        return if status.success?

        reason = status.signaled? ? "signal #{status.termsig}" : "exit status #{status.exitstatus}"
        diagnostics.rewind
        detail = diagnostics.read.strip
        message = "could not compile #{path} (#{reason})"
        message += "\n#{detail}" unless detail.empty?
        raise Gem::InvalidSpecificationException, message
      end
    end
  end
end
