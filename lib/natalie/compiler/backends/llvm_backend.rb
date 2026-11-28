require 'digest'
require 'fileutils'
require 'shellwords'
require 'tmpdir'
require_relative 'llvm_backend/ir'
require_relative 'llvm_backend/native_extensions'
require_relative 'llvm_backend/units'
require_relative 'llvm_backend/build_cache'

module Natalie
  class Compiler
    class LlvmBackend
      include NativeBuild::PkgConfig

      ROOT_DIR = File.expand_path('../../../..', __dir__)
      RUNTIME_BRIDGE = File.join(ROOT_DIR, 'build/llvm_runtime.o').freeze
      RUNTIME_OBJECTS = [RUNTIME_BRIDGE, File.join(ROOT_DIR, 'build/llvm_main.o')].freeze

      def initialize(instructions, compiler:, compiler_context:)
        @instructions = instructions
        @compiler = compiler
        @compiler_context = compiler_context
        raise CompileError, 'LLVM backend requires a 64-bit host' unless [0].pack('J').bytesize == 8
        @compiler_context.merge!(compile_cxx_flags: [], compile_ld_flags: [])
        @native_extensions = NativeExtensions.new(compiler: compiler, backend: self)
      end

      attr_reader :compiler_context

      def ir
        @ir ||=
          IR.new(
            @instructions,
            source_path: @compiler_context.fetch(:source_path),
            required_files: @compiler_context.fetch(:required_ruby_files),
            native_extensions: @native_extensions,
            module_initializer: initializer?,
            entrypoint: entrypoint_name,
            repl: @compiler.repl?,
            units: units,
            debug_info: @compiler.build != 'release',
          ).generate
      end

      def compile_to_object_file(path)
        require_relative 'llvm_backend/native'
        if @compiler.build_dir
          return(
            build_cache.lock do
              objects = cached_objects + extension_objects
              if objects.size == 1
                FileUtils.cp(objects.first, path)
              else
                @native_extensions.merge_objects(objects, path)
              end
            end
          )
        end
        source = ir
        extensions = extension_objects
        unless @native_extensions.active? || initializer? || native_constants? || extensions.any?
          return Native.new(build: @compiler.build).emit_object(source, path)
        end
        with_object_directory(path) do |dir|
          ruby_object = File.join(dir, 'ruby.o')
          Native.new(build: @compiler.build).emit_object(source, ruby_object)
          objects = [ruby_object]
          if @native_extensions.active? || initializer?
            native_object = File.join(dir, 'native.o')
            @native_extensions.compile(native_object, library_initializer: initializer_name)
            objects << native_object
          end
          objects.concat(native_constant_objects(dir))
          objects.concat(extensions)
          @native_extensions.merge_objects(objects, path)
        end
      end

      # The compiled `.rs` and `.c` extensions this program requires.
      def extension_objects
        rust_extension_objects + c_extension_objects
      end

      def compile_to_binary
        if @compiler.options[:keep_source] && !@compiler.build_dir
          write_files_for_debugging.each { |path| puts "source file path is: #{path}" }
        end
        runtime_objects = library? || @custom_entrypoint ? [RUNTIME_BRIDGE] : RUNTIME_OBJECTS
        missing = runtime_objects.reject { |path| File.file?(path) }
        raise CompileError, 'Build the LLVM runtime bridge first: bundle exec rake llvm_runtime' unless missing.empty?
        if @compiler.build_dir
          return(
            build_cache.lock do
              objects = [*cached_objects, *runtime_objects]
              objects << build_cache.native_object(entrypoint, name: 'entrypoint') if @custom_entrypoint && !library?
              link(objects)
            end
          )
        end
        Dir.mktmpdir do |dir|
          object = File.join(dir, 'program.o')
          require_relative 'llvm_backend/native'
          Native.new(build: @compiler.build).emit_object(ir, object)
          objects = [object, *runtime_objects]
          if @custom_entrypoint && !library?
            main = entrypoint
            main.out_path = File.join(dir, 'entrypoint.o')
            objects << main.compile_object_file
          end
          if @native_extensions.active? || library?
            native_object = File.join(dir, 'native.o')
            initializer = initializer_name
            @native_extensions.compile(native_object, library_initializer: initializer)
            objects << native_object
          end
          objects.concat(native_constant_objects(dir))
          link(objects)
        end
      end

      def write_files_for_debugging
        source = ir
        sources = [[@compiler_context.fetch(:source_path), source], *(@units&.sources || {}).to_a]
        paths =
          sources.map do |source_path, unit|
            file = Tempfile.create([File.basename(source_path), '.ll'])
            file.write(unit)
            file.close
            file.path
          end
        if @native_extensions.active? || library?
          out = @native_extensions.out_file
          out.library_initializer = initializer_name
          paths << out.write_source_to_tempfile
        end
        paths
      end

      def write_assembly_files
        require_relative 'llvm_backend/native'
        source = ir
        sources = [[@compiler_context.fetch(:source_path), source], *(@units&.sources || {}).to_a]
        native = Native.new(build: @compiler.build)
        paths =
          sources.map do |source_path, unit|
            file = Tempfile.create([File.basename(source_path), '.s'])
            file.close
            native.emit_assembly(unit, file.path)
            file.path
          end
        if @native_extensions.active? || library?
          out = @native_extensions.out_file
          out.library_initializer = initializer_name
          paths << out.write_assembly_file
        end
        paths
      end

      def profile_app!
        @compiler_context.fetch(:compile_cxx_flags) << '-DNAT_NATIVE_PROFILER'
        @custom_entrypoint = true
      end

      def print_objects!
        @compiler_context.fetch(:compile_cxx_flags) << '-DNAT_PRINT_OBJECTS'
        @custom_entrypoint = true
      end

      def initializer?
        %w[object shared-object].include?(@compiler.compilation_type)
      end

      def initializer_name
        NativeBuild.object_name(@compiler.out_path || @compiler_context.fetch(:source_path)) if initializer?
      end

      def object_namespace
        Units.id(@compiler.out_path || @compiler_context.fetch(:source_path)) if @compiler.compilation_type == 'object'
      end

      def entrypoint_name
        object_namespace ? "nat_llvm_eval_#{object_namespace}" : 'nat_llvm_eval'
      end

      private

      def with_object_directory(output)
        if NativeBuild::DARWIN && @compiler.build != 'release'
          directory = "#{File.expand_path(output)}.objects"
          FileUtils.mkdir_p(directory)
          yield directory
        else
          Dir.mktmpdir { |directory| yield directory }
        end
      end

      def entrypoint
        data = NativeBuild::TransformData.new
        data.top[:llvm] = '#include "natalie/llvm_runtime.hpp"'
        # Native dependencies initialize in the LLVM sidecar, not twice here.
        context = @compiler_context.merge(required_cpp_files: {})
        backend = Struct.new(:compiled_files, :compiler_context).new({}, context)
        NativeBuild::SourceFile.new(
          type: :main,
          body: 'return nat_llvm_unpack(nat_llvm_eval(env, nat_llvm_pack(self)));',
          transform_data: data,
          ruby_path: @compiler_context.fetch(:source_path),
          compiler: @compiler,
          backend: backend,
        )
      end

      def units
        return unless @compiler.build_dir

        @units ||=
          Units.new(
            required_files: @compiler_context.fetch(:required_ruby_files),
            native_extensions: @native_extensions,
            namespace: object_namespace,
            debug_info: @compiler.build != 'release',
          )
      end

      def build_cache
        @build_cache ||= BuildCache.new(@compiler, @compiler_context.fetch(:source_path))
      end

      def cached_objects
        require_relative 'llvm_backend/native'
        main_source = ir # Recursively generates the independent loaded-file units.
        native = Native.new(build: @compiler.build)
        objects = [build_cache.llvm_object('main', main_source, native)]
        units.sources.each { |path, source| objects << build_cache.llvm_object(Units.id(path), source, native) }
        if @native_extensions.active? || library?
          out = @native_extensions.out_file
          out.library_initializer = initializer_name
          objects << build_cache.native_object(out)
        end
        objects.concat(native_constant_objects(File.join(@compiler.build_dir, 'c_constants')))
        objects
      end

      def link(objects)
        puts 'linking...' if @compiler.build_dir && !@compiler.build_quietly?
        NativeBuild::Linker.new(
          in_paths: objects + extension_objects,
          out_path: @compiler.out_path,
          compiler: @compiler,
          compiler_context: @compiler_context,
          keep_inputs: true,
        ).link
        puts 'done' if @compiler.build_dir && !@compiler.build_quietly?
      end

      def library?
        initializer? || @compiler.repl?
      end

      def native_constants?
        @compiler_context.fetch(:native_constants, []).any?
      end

      # Compiles the C sidecar holding this program's `__constant__` values:
      # each constant's value as `<symbol>` and whether its macro is defined
      # as `<symbol>_defined`, read by NativeConstantInstruction.
      def native_constant_objects(directory)
        return [] unless native_constants?

        source = native_constant_source
        flags = native_constant_flags
        key = Digest::SHA256.hexdigest([source, *flags, `#{c_compiler.shelljoin} --version 2>&1`].join("\0"))
        FileUtils.mkdir_p(directory)
        object = File.join(directory, "constants-#{key[0, 16]}.o")
        return [object] if File.file?(object)

        c_path = File.join(directory, "constants-#{key[0, 16]}.c")
        File.write(c_path, source)
        temporary = "#{object}.#{Process.pid}"
        command = [*c_compiler, '-c', '-fPIC', *flags, c_path, '-o', temporary]
        puts command.shelljoin if @compiler.debug == 'cc-cmd'
        output = `#{command.shelljoin} 2>&1`
        raise CompileError, "Could not compile __constant__ values:\n#{output}" unless $?.success?

        File.rename(temporary, object)
        [object]
      end

      def c_extension_objects
        files = @compiler_context.fetch(:required_c_files, [])
        return [] if files.empty?

        directory = File.join(@compiler.build_dir || Dir.tmpdir, 'c_extensions')
        FileUtils.mkdir_p(directory)
        flags = native_constant_flags
        version = `#{c_compiler.shelljoin} --version 2>&1`
        files.map do |path|
          key = Digest::SHA256.hexdigest([File.read(path), *flags, version].join("\0"))
          object = File.join(directory, "#{File.basename(path, '.c')}-#{key[0, 16]}.o")
          unless File.file?(object)
            temporary = "#{object}.#{Process.pid}"
            command = [*c_compiler, '-c', '-fPIC', *flags, path, '-o', temporary]
            puts command.shelljoin if @compiler.debug == 'cc-cmd'
            output = `#{command.shelljoin} 2>&1`
            raise CompileError, "Could not compile #{path}:\n#{output}" unless $?.success?

            File.rename(temporary, object)
          end
          object
        end
      end

      def native_constant_source
        lines = ['#define _GNU_SOURCE', '#define _DARWIN_C_SOURCE']
        @compiler_context
          .fetch(:c_includes, [])
          .each do |header, guard|
            lines << "#ifdef #{guard}" if guard
            lines << "#include #{header}"
            lines << '#endif' if guard
          end
        @compiler_context
          .fetch(:native_constants)
          .each do |constant|
            symbol = constant.fetch(:symbol)
            macro = constant.fetch(:macro)
            type = constant.fetch(:unsigned) ? 'unsigned long long' : 'long long'
            lines << "#ifdef #{macro}"
            lines << "const #{type} #{symbol} = (#{type})(#{macro});"
            lines << "const int #{symbol}_defined = 1;"
            lines << '#else'
            lines << "const #{type} #{symbol} = 0;"
            lines << "const int #{symbol}_defined = 0;"
            lines << '#endif'
          end
        lines << ''
        lines.join("\n")
      end

      # The include and define flags the native C++ sidecar compiles with.
      def native_constant_flags
        flags = ['-I', File.join(ROOT_DIR, 'build')]
        flags.concat(Shellwords.split(ENV.fetch('NAT_CXX_FLAGS', '')).grep(/\A-[DUI]/))
        package_compile_flags.each { |package_flags| flags.concat(Shellwords.split(package_flags.to_s)) }
        @compiler_context
          .fetch(:compile_cxx_flags, [])
          .each { |extra| flags.concat(Shellwords.split(extra).grep(/\A-[DUI]/)) }
        flags
      end

      def c_compiler
        Shellwords.split(ENV.fetch('CC', 'cc'))
      end

      RUST_RUNTIME_METADATA = File.join(ROOT_DIR, 'build/libnatalie_runtime.rmeta').freeze

      # Compiles each required `.rs` extension against the runtime metadata.
      # Objects are cached by source and flags under the build directory.
      def rust_extension_objects
        files = @compiler_context.fetch(:required_rust_files, {})
        return [] if files.empty?

        unless File.file?(RUST_RUNTIME_METADATA)
          raise CompileError, 'Build the Rust runtime first: bundle exec rake build'
        end

        directory = File.join(@compiler.build_dir || Dir.tmpdir, 'rust_extensions')
        FileUtils.mkdir_p(directory)
        files.map do |path, name|
          flags = rust_extension_flags
          key = Digest::SHA256.hexdigest([File.read(path), flags, File.mtime(RUST_RUNTIME_METADATA).to_f].join("\0"))
          object = File.join(directory, "#{name}-#{key[0, 16]}.o")
          unless File.file?(object)
            # rustc names its intermediate files after the output, so
            # concurrent builds of one extension need distinct outputs.
            temporary = File.join(directory, "#{name}-#{key[0, 16]}-#{Process.pid}.o")
            command = [ENV.fetch('RUSTC', 'rustc'), *flags, path, '-o', temporary]
            puts command.shelljoin if @compiler.debug == 'cc-cmd'
            output = `#{command.shelljoin} 2>&1`
            raise CompileError, "Could not compile Rust extension #{path}:\n#{output}" unless $?.success?

            File.rename(temporary, object)
          end
          object
        end
      end

      def rust_extension_flags
        mode = @compiler.build == 'release' ? %w[-C opt-level=3] : %w[-C debuginfo=2]
        [
          '--edition=2021',
          '--crate-type=lib',
          '--emit=obj',
          '-C',
          'panic=abort',
          '-C',
          'relocation-model=pic',
          *mode,
          '--extern',
          "natalie_runtime=#{RUST_RUNTIME_METADATA}",
        ]
      end
    end
  end
end
