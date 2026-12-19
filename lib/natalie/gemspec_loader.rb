require 'digest'
require 'ffi'
require 'tempfile'
require_relative 'compiler/native_build'
require_relative 'compiler/backends/llvm_backend/object_cache'
require_relative 'default_gems'

module Natalie
  class GemspecLoader
    def initialize(cache)
      @cache = cache
      @libraries = []
      @validated = {}
    end

    def validate(source)
      digest = Digest::SHA256.hexdigest(source)
      path = File.join(@cache, "#{digest}.gemspec")
      File.binwrite(path, source)
      library = temporary_library(digest)
      compile(path, library) unless File.file?(library)
      unless evaluate(library).is_a?(Gem::Specification)
        raise Gem::InvalidSpecificationException, 'expected a Gem::Specification'
      end
      @validated[digest] = library
    end

    def install(path)
      return unless File.file?(path)
      source = File.binread(path)
      # RubyGems generates this source. Only promote the exact bytes we validated.
      library = @validated.delete(Digest::SHA256.hexdigest(source))
      prepare(path, source, library)
    end

    def remove(path)
      paths(path).each { |file| FileUtils.rm_f(file) }
    end

    def call(path)
      # RubyGems can rediscover the shipped specs after Specification.reset.
      # A user installation of the same name and version has a different path.
      if File.dirname(path) == DefaultGems::SPEC_DIR
        spec = DefaultGems.specs.find { |candidate| candidate.loaded_from == path }
        return spec if spec
      end

      evaluate(prepare(path, File.binread(path)))
    end

    private

    def compiler_path
      ENV.fetch('NAT_GEMSPEC_COMPILER') { RbConfig.ruby }
    end

    def paths(path)
      base = File.join(File.dirname(path), 'natalie', File.basename(path, '.gemspec'))
      ["#{base}.#{RbConfig::CONFIG.fetch('SOEXT')}", "#{base}.meta"]
    end

    def temporary_library(digest, key = digest)
      # NativeBuild strips the build/ prefix from initializer names. Keep
      # the symbol stable when promoting a validated spec to its final path.
      directory = File.join(@cache, key, 'build')
      FileUtils.mkdir_p(directory)
      File.join(directory, "gemspec_#{digest}.#{RbConfig::CONFIG.fetch('SOEXT')}")
    end

    def prepare(path, source, validated = nil)
      digest = Digest::SHA256.hexdigest(source)
      key = Digest::SHA256.hexdigest("#{File.expand_path(path)}\0#{digest}")
      local = temporary_library(digest, key)
      return local if !validated && File.file?(local)

      unless File.basename(File.dirname(path)) == 'specifications' && source.lines[1]&.start_with?('# stub: ')
        compile(path, local)
        return local
      end

      @compiler_digest ||= Digest::SHA256.hexdigest(File.binread(compiler_path))
      identity = Digest::SHA256.hexdigest("gemspec-v1:#{@compiler_digest}:#{RUBY_PLATFORM}:#{key}")
      library, metadata = paths(path)
      return local if restore(library, metadata, identity, local)

      store = Compiler::LlvmBackend::ObjectCache.open unless ENV['NAT_NO_CACHE'] == '1'
      return local if !validated && store && restore(store.program_path(identity), nil, identity, local)

      if validated
        FileUtils.cp(validated, local)
      else
        compile(path, local)
      end
      data = File.binread(local)
      header = "#{identity} #{Digest::SHA256.hexdigest(data)}"
      unless publish(library, metadata, header, data)
        store&.publish_program(store.program_path(identity), local, header)
      end
      local
    end

    def restore(library, metadata, identity, local)
      return false unless File.file?(library) && (!metadata || File.file?(metadata))
      File.open(library, 'rb') do |file|
        header = metadata ? File.read(metadata) : file.gets
        key, digest = header.to_s.split
        return false unless key == identity
        data = file.read
        return false unless Digest::SHA256.hexdigest(data) == digest
        File.utime(Time.now, Time.now, library) unless metadata
        File.binwrite(local, data)
        warn "Reusing gemspec #{library}" if ENV['NAT_VERBOSE'] == '1'
        true
      end
    rescue SystemCallError, IOError
      false
    end

    def publish(library, metadata, header, data)
      directory = File.dirname(library)
      FileUtils.mkdir_p(directory)
      [[library, data], [metadata, header]].each do |path, bytes|
        Tempfile.create('gemspec-', directory) do |file|
          file.binmode
          file.write(bytes)
          file.close
          File.rename(file.path, path)
        end
      end
      true
    rescue SystemCallError, IOError
      false
    end

    def evaluate(library_path)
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

    def compile(path, library_path)
      Tempfile.create('gemspec-compiler', @cache) do |diagnostics|
        command = [compiler_path, '--disable-gems', '--compilation-type=shared-object', '-c', library_path, path]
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
