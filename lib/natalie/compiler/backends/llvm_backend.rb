require 'digest'
require 'fileutils'
require 'shellwords'
require 'tempfile'
require 'tmpdir'
require_relative '../native_build'
require_relative '../flags'
require_relative 'llvm_backend/ir'
require_relative 'llvm_backend/units'
require_relative 'llvm_backend/build_cache'
require_relative 'llvm_backend/object_cache'
require_relative 'llvm_backend/gem_object_cache'

module Natalie
  class Compiler
    class LlvmBackend
      def initialize(instructions, compiler:, compiler_context:)
        @instructions = instructions
        @compiler = compiler
        @compiler_context = compiler_context
        raise CompileError, 'LLVM backend requires a 64-bit host' unless [0].pack('J').bytesize == 8
        @compiler_context.merge!(compile_c_flags: [], compile_ld_flags: [])
      end

      attr_reader :compiler_context

      def self.gem_object_cache(build)
        require_relative 'llvm_backend/native'
        GemObjectCache.new(build) { Native.new(build:).cache_key }
      end

      def ir
        @ir ||=
          IR.new(
            @instructions,
            source_path: @compiler_context.fetch(:source_path),
            required_files: @compiler_context.fetch(:required_ruby_files),
            module_initializer: initializer?,
            initializer_name: library_initializer_name,
            entrypoint: entrypoint_name,
            repl: @compiler.repl?,
            units: units,
            debug_info: @compiler.build != 'release',
          ).generate
      end

      def compile_to_object_file(path)
        require_relative 'llvm_backend/native'
        archives = @compiler_context.fetch(:required_c_archives).keys
        if @compiler.build_dir
          return(
            build_cache.lock do
              objects = cached_objects + extension_objects + archives
              if objects.size == 1
                FileUtils.cp(objects.first, path)
              else
                merge_objects(objects, path)
              end
            end
          )
        end
        source = ir
        extensions = extension_objects + archives
        return Native.new(build: @compiler.build).emit_object(source, path) unless native_constants? || extensions.any?
        with_object_directory(path) do |dir|
          ruby_object = File.join(dir, 'ruby.o')
          Native.new(build: @compiler.build).emit_object(source, ruby_object)
          objects = [ruby_object]
          objects.concat(native_constant_objects(dir))
          objects.concat(extensions)
          merge_objects(objects, path)
        end
      end

      # Combines objects into one relocatable object for object output.
      def merge_objects(paths, output)
        command = [*c_compiler, '-r', '-nostdlib']
        command << '-no-pie' unless NativeBuild::DARWIN
        command.concat([*paths, '-o', output])
        puts command.shelljoin if @compiler.debug == 'cc-cmd'
        result = `#{command.shelljoin} 2>&1`
        raise CompileError, "Could not combine objects:\n#{result}" unless $?.success?
      end

      # The compiled `.rs` and `.c` extensions this program requires.
      def extension_objects
        rust_extension_objects + c_extension_objects + declared_c_extension_objects
      end

      def compile_to_binary
        if @compiler.options[:keep_source] && !@compiler.build_dir
          write_files_for_debugging.each { |path| puts "source file path is: #{path}" }
        end
        if @compiler.build_dir
          return(
            build_cache.lock do
              objects = cached_objects
              objects << main_object(File.join(@compiler.build_dir, 'llvm')) unless library?
              link(objects)
            end
          )
        end
        Dir.mktmpdir do |dir|
          @object_cache = ObjectCache.open if @compiler.build == 'release' && !@compiler.debug &&
            !@compiler.options[:keep_source] && ENV['NAT_NO_CACHE'] != '1'
          object = File.join(dir, 'program.o')
          emit_object(ir, object)
          objects = [object]
          if units
            units.sources.each do |path, source|
              next unless source
              path = File.join(dir, "#{Units.id(path)}.o")
              emit_object(source, path)
              objects << path
            end
          end
          objects << main_object(dir) unless library?
          objects.concat(native_constant_objects(dir))
          link(objects)
          @object_cache&.publish
        end
      end

      def precompile_gem(gem_dir)
        self
          .class
          .gem_object_cache(@compiler.build)
          .publish(gem_dir) do |source_dir, objects|
            @precompile_gem_dir = source_dir
            ir
            keys = @compiler_context.fetch(:gem_object_keys)
            units
              .sources
              .each_with_object({}) do |(path, source), manifest|
                next unless (key = keys[path])
                id = Units.id(path)
                object = File.join(objects, "#{id}.o")
                native.emit_object(source, object)
                manifest[id] = {
                  'key' => key,
                  'object' => Digest::SHA256.hexdigest(File.binread(object)),
                  'dependencies' => units.dependencies.fetch(path).uniq,
                }
              end
          end
      end

      def precompile_rubygems
        build_cache.lock do
          objects = cached_objects.drop(1) + extension_objects
          RubyGemsCache.publish(@compiler_context, objects, native.cache_key)
        end
      end

      # An executable's `main`, which runs the program through nat_rust_main.
      def main_object(dir)
        require_relative 'llvm_backend/native'
        path = File.join(dir, "main-#{entrypoint_name}-#{main_flags}.o")
        return path if File.file?(path)

        FileUtils.mkdir_p(dir)
        Native.new(build: @compiler.build).emit_object(<<~LLVM, path)
          declare i32 @nat_rust_main(i32, ptr, ptr, i32)
          declare i32 @#{entrypoint_name}(ptr, i64, ptr)

          define i32 @main(i32 %argc, ptr %argv) {
          entry:
            %status = call i32 @nat_rust_main(i32 %argc, ptr %argv, ptr @#{entrypoint_name}, i32 #{main_flags})
            ret i32 %status
          }
        LLVM
        path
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
        paths
      end

      # Flags for nat_rust_main (src/top_level.rs).
      MAIN_PROFILE = 1
      MAIN_PRINT_OBJECTS = 2

      def profile_app!
        @main_flags = main_flags | MAIN_PROFILE
      end

      def print_objects!
        @main_flags = main_flags | MAIN_PRINT_OBJECTS
      end

      def main_flags
        @main_flags || 0
      end

      def initializer?
        %w[object shared-object].include?(@compiler.compilation_type)
      end

      def initializer_name
        NativeBuild.object_name(@compiler.out_path || @compiler_context.fetch(:source_path)) if initializer?
      end

      # The `<name>` in a library's exported `nat_init_<name>`: the object
      # name for object and shared output, `libnat` for the REPL.
      def library_initializer_name
        @compiler.repl? ? nil : initializer_name
      end

      def object_namespace
        Units.id(@compiler.out_path || @compiler_context.fetch(:source_path)) if @compiler.compilation_type == 'object'
      end

      def entrypoint_name
        object_namespace ? "nat_llvm_eval_#{object_namespace}" : 'nat_llvm_eval'
      end

      private

      def emit_object(source, path)
        return native.emit_object(source, path) unless @object_cache

        @object_cache.emit(native, source, path)
      end

      def with_object_directory(output)
        if NativeBuild::DARWIN && @compiler.build != 'release'
          directory = "#{File.expand_path(output)}.objects"
          FileUtils.mkdir_p(directory)
          yield directory
        else
          Dir.mktmpdir { |directory| yield directory }
        end
      end

      def units
        gem_objects = @compiler_context[:gem_objects]
        precompiled_files = @compiler_context.fetch(:precompiled_ruby_files)
        unless @object_cache || @compiler.build_dir || gem_objects&.any? || @precompile_gem_dir ||
                 precompiled_files.any?
          return
        end

        @units ||=
          Units.new(
            required_files: @compiler_context.fetch(:required_ruby_files),
            namespace: object_namespace,
            debug_info: @compiler.build != 'release',
            gem_objects: gem_objects || {},
            gem_dir: @precompile_gem_dir,
            archive_paths: @compiler_context[:archive_paths],
            linked_paths: @compiler_context.fetch(:linked_paths, {}),
            precompiled_files:,
          )
      end

      def native
        require_relative 'llvm_backend/native'
        @native ||= Native.new(build: @compiler.build)
      end

      def build_cache
        @build_cache ||= BuildCache.new(@compiler, @compiler_context.fetch(:source_path))
      end

      def cached_objects
        main_source = ir # Recursively generates the independent loaded-file units.
        source_path = @compiler_context.fetch(:source_path)
        objects = [build_cache.llvm_object('main', main_source, native, source_path:)]
        units.sources.each do |path, source|
          next unless source
          objects << build_cache.llvm_object(Units.id(path), source, native, source_path: path, shared: true)
        end
        objects.concat(native_constant_objects(File.join(@compiler.build_dir, 'c_constants')))
        objects
      end

      def link(objects)
        return link_objects(objects) unless units&.objects&.any?

        Dir.mktmpdir do |directory|
          units.objects.each do |path, bytes|
            object = File.join(directory, "#{Units.id(path)}.o")
            File.binwrite(object, bytes)
            objects << object
          end
          link_objects(objects)
        end
      end

      def link_objects(objects)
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

      # Compiles the C sidecar holding this program's `c_constant!` values:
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

        # Different programs can share this object key while holding different build locks.
        Tempfile.create(%w[constants- .c], directory) do |file|
          file.write(source)
          file.close
          temporary = "#{file.path}.o"
          command = [*c_compiler, '-c', '-fPIC', *flags, file.path, '-o', temporary]
          puts command.shelljoin if @compiler.debug == 'cc-cmd'
          output = `#{command.shelljoin} 2>&1`
          raise CompileError, "Could not compile c_constant! values:\n#{output}" unless $?.success?

          File.rename(temporary, object)
        ensure
          File.unlink(temporary) if temporary && File.exist?(temporary)
        end
        [object]
      end

      def c_extension_objects
        files = @compiler_context.fetch(:required_c_files, [])
        return [] if files.empty?

        flags = native_constant_flags
        return files.map { |path| build_cache.c_object(path, c_compiler, flags) } if @compiler.build_dir

        directory = File.join(Dir.tmpdir, 'c_extensions')
        FileUtils.mkdir_p(directory)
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

      def declared_c_extension_objects
        @compiler_context
          .fetch(:required_c_extensions)
          .map do |path, (source, define, includes)|
            flags = native_constant_flags + ['-I', File.join(Layout::ROOT, 'include/natalie/cext'), define]
            includes.each { |directory| flags.concat(['-I', directory]) }
            flags << '-O2' if @compiler.build == 'release'
            flags.concat([Flags::SANITIZE_FLAG, '-fno-omit-frame-pointer']) if @compiler.build == 'sanitized'
            if @compiler.build_dir
              build_cache.c_object(source, c_compiler, flags, declaration: path)
            else
              directory = File.join(Dir.tmpdir, 'natalie-c-extensions')
              cache = BuildCache.new(@compiler, path, build_directory: directory)
              cache.lock { cache.c_object(source, c_compiler, flags, declaration: path) }
            end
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

      # The include and define flags the native C sidecar compiles with.
      def native_constant_flags
        flags = ['-I', Layout::BUILD_DIR]
        flags.concat(Shellwords.split(ENV.fetch('NAT_CFLAGS', '')))
        packages = NativeBuild::PkgConfig
        flags.concat(packages.compile_flags(packages.libraries(@compiler_context)))
        @compiler_context.fetch(:compile_c_flags, []).each { |extra| flags.concat(Shellwords.split(extra)) }
        flags
      end

      def c_compiler
        Shellwords.split(ENV.fetch('CC', 'cc'))
      end

      RUNTIME_METADATA = File.join(Layout::BUILD_DIR, 'libnatalie_runtime.rmeta').freeze

      # Compiles each required `.rs` extension against the runtime metadata.
      # Objects are cached by source and flags under the build directory.
      def rust_extension_objects
        files = @compiler_context.fetch(:required_rust_files, {})
        return [] if files.empty?

        raise CompileError, 'Build the Rust runtime first: bundle exec rake build' unless File.file?(RUNTIME_METADATA)

        mode = @compiler.build == 'release' ? 'release' : 'debug'
        files.map do |path, name|
          if path == File.join(Layout::LIB_DIR, "#{name}.rs")
            bundled = File.join(Layout::NATIVE_DIR, 'rust', mode, "#{name}.o")
            next bundled if File.file?(bundled)
          end

          directory = File.join(@compiler.build_dir || Dir.tmpdir, 'rust_extensions')
          FileUtils.mkdir_p(directory)
          flags = NativeBuild.rust_extension_flags(mode, RUNTIME_METADATA)
          key = Digest::SHA256.hexdigest([File.read(path), flags, File.mtime(RUNTIME_METADATA).to_f].join("\0"))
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
    end
  end
end
