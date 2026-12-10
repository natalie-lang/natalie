require 'digest'

module Natalie
  class Compiler
    class LlvmBackend
      # File entrypoints and return tokens cross object boundaries. Everything
      # else, including closures and literal caches, remains private to a unit.
      class Units
        attr_reader :sources, :objects, :dependencies

        def initialize(
          required_files:,
          namespace: nil,
          debug_info: false,
          gem_objects: {},
          gem_dir: nil,
          precompiled_files: {}
        )
          @debug_info = debug_info
          @namespace = namespace ? "#{namespace}_" : ''
          @required_files = required_files
          @sources = {}
          @objects = {}
          @dependencies = {}
          @gem_objects = gem_objects
          @gem_dir = gem_dir
          @precompiled_files = precompiled_files
        end

        def self.id(path)
          Digest::SHA256.hexdigest(path == '-e' ? path : File.expand_path(path))
        end

        def entrypoint(path)
          "nat_llvm_file_#{@namespace}#{self.class.id(path)}"
        end

        def return_token(path)
          "nat_llvm_file_return_#{@namespace}#{self.class.id(path)}"
        end

        def load(path)
          return if @precompiled_files.key?(path)
          if @gem_dir
            @dependencies[@generating] << path if @generating
            return unless path.start_with?("#{@gem_dir}#{File::SEPARATOR}")
          end
          return if @sources.key?(path)

          @sources[path] = nil # Cyclic requires refer to the entrypoint already being built.
          if (cached = @gem_objects[path])
            warn "Reusing gem object for #{path}" if ENV['NAT_VERBOSE'] == '1'
            object, dependencies = cached
            @objects[path] = object
            dependencies.each { |dependency| load(dependency) }
            return
          end

          parent = @generating
          @generating = path
          @dependencies[path] = [] if @gem_dir
          @sources[path] = IR.new(
            @required_files.fetch(path).instructions,
            source_path: path,
            function_name: entrypoint(path),
            module_entry: true,
            required_files: @required_files,
            units: self,
            debug_info: @debug_info,
          ).generate
          @generating = parent
        end
      end
    end
  end
end
