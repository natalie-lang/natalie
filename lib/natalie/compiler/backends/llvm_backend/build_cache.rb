require 'digest'
require 'json'
require 'fileutils'
require 'shellwords'
require 'tempfile'

module Natalie
  class Compiler
    class LlvmBackend
      class BuildCache
        COMPILER_ENV = %w[
          CPATH
          CPLUS_INCLUDE_PATH
          C_INCLUDE_PATH
          SDKROOT
          MACOSX_DEPLOYMENT_TARGET
          NIX_CFLAGS_COMPILE
          NIX_LDFLAGS
        ].freeze

        def initialize(compiler, source_path, build_directory: compiler.build_dir)
          @compiler = compiler
          @shared_llvm_directory = File.expand_path('llvm_units', build_directory)
          @directory =
            File.join(
              File.expand_path(build_directory),
              'llvm',
              Units.id(source_path),
              compiler.repl? ? 'repl' : compiler.compilation_type,
            )
          FileUtils.mkdir_p(@directory)
        end

        def lock
          # Keep the lock inode: unlinking it could let a third compiler bypass
          # a second compiler already waiting on the original inode.
          File.open(File.join(@directory, 'build.lock'), File::RDWR | File::CREAT) do |file|
            file.flock(File::LOCK_EX)
            yield
          ensure
            file.flock(File::LOCK_UN)
          end
        end

        def llvm_object(name, source, native, source_path:, shared: false)
          path = File.join(@directory, "#{name}.o")
          ir_path = File.join(@directory, "#{name}.ll")
          write_if_changed(ir_path, source)
          puts "source file path is: #{ir_path}" if @compiler.options[:keep_source]
          source_digest = Digest::SHA256.hexdigest(source)
          key = digest(['llvm-ir-sha256-v1', source_digest, native.cache_key, @compiler.build])
          cached(path, key, source_path, shared:) { |temporary| native.emit_object(source, temporary) }
          path
        end

        def native_object(out, name: 'native')
          path = File.join(@directory, "#{name}.o")
          source_path = File.join(@directory, "#{name}.cpp")
          write_if_changed(source_path, out.merged_source)
          out.cpp_path = source_path
          out.out_path = path
          command = out.compiler_command
          key = digest([out.merged_source, command, compiler_identity, COMPILER_ENV.map { |name| [name, ENV[name]] }])
          dependencies = File.join(@directory, "#{name}.d")
          cached(path, key, source_path) do |temporary|
            out.out_path = temporary
            out.dependency_file = "#{temporary}.d"
            begin
              out.compile_object_file(force: true)
              File.rename(out.dependency_file, dependencies)
              dependency_paths = Shellwords.split(File.read(dependencies).gsub("\\\n", ' ').gsub('$$', '$')).drop(1)
              dependency_paths.uniq.to_h { |file| [file, fingerprint(file)] }
            ensure
              File.unlink(out.dependency_file) if File.exist?(out.dependency_file)
            end
          end
          path
        end

        # Compiles a required `.c` extension, rebuilding it when the source,
        # the flags, or any header it includes changes.
        def c_object(source, compiler, flags, declaration: nil)
          identity = digest([File.expand_path(source), declaration])
          name = "c-#{File.basename(source, '.c')}-#{identity[0, 12]}"
          path = File.join(@directory, "#{name}.o")
          key = digest([File.binread(source), compiler, flags, compiler_identity])
          cached(path, key, source) do |temporary|
            dependency_file = "#{temporary}.d"
            begin
              command = [*compiler, '-c', '-fPIC', *flags, '-MD', '-MF', dependency_file, source, '-o', temporary]
              puts command.shelljoin if @compiler.debug == 'cc-cmd'
              output = `#{command.shelljoin} 2>&1`
              raise CompileError, "Could not compile #{source}:\n#{output}" unless $?.success?

              dependency_paths = Shellwords.split(File.read(dependency_file).gsub("\\\n", ' ').gsub('$$', '$')).drop(1)
              dependency_paths.uniq.to_h { |file| [file, fingerprint(file)] }
            ensure
              File.unlink(dependency_file) if File.exist?(dependency_file)
            end
          end
          path
        end

        private

        # The key includes the complete IR and the LLVM target configuration.
        # Publish completed objects atomically so unrelated programs can use
        # them without waiting on each other's program locks.
        def shared_llvm_object(key)
          path = File.join(@shared_llvm_directory, "#{key}.o")
          return path if File.size?(path)

          FileUtils.mkdir_p(@shared_llvm_directory)
          File.open("#{path}.lock", File::RDWR | File::CREAT) do |lock|
            lock.flock(File::LOCK_EX)
            unless File.size?(path)
              Tempfile.create(%w[unit- .o], @shared_llvm_directory) do |file|
                file.close
                yield file.path
                raise CompileError, 'Compiler did not produce a nonempty object' unless File.size?(file.path)

                File.rename(file.path, path)
              end
            end
          end
          path
        end

        def cached(path, key, source_path, shared: false)
          label = source_path.delete_prefix(File.join(Dir.pwd, ''))
          manifest_path = "#{path}.json"
          manifest =
            begin
              JSON.parse(File.read(manifest_path)) if File.file?(manifest_path)
            rescue JSON::ParserError
              nil
            end
          if File.file?(path) && File.size?(path) && manifest.is_a?(Hash) && manifest['key'] == key &&
               manifest.fetch('dependencies', {}).all? { |file, signature| fingerprint(file) == signature }
            puts "unchanged: #{label}" if @compiler.build_dir && ENV['NAT_VERBOSE'] && !@compiler.build_quietly?
            return
          end
          compiled = !shared
          Tempfile.create(%w[object- .o], @directory) do |file|
            file.close
            if shared
              unit =
                shared_llvm_object(key) do |output|
                  compiled = true
                  yield output
                end
              File.binwrite(file.path, File.binread(unit))
            else
              dependencies = yield(file.path)
            end
            raise CompileError, 'Compiler did not produce a nonempty object' unless File.size?(file.path)
            File.rename(file.path, path)
            write_if_changed(
              manifest_path,
              JSON.generate({ key: key, dependencies: dependencies.is_a?(Hash) ? dependencies : {} }),
            )
          end
          puts "compiled: #{label}" if compiled && @compiler.build_dir && !@compiler.build_quietly?
        end

        def write_if_changed(path, content)
          return if File.file?(path) && File.binread(path) == content

          Tempfile.create(%w[source- .tmp], @directory) do |file|
            file.binmode
            file.write(content)
            file.close
            File.rename(file.path, path)
          end
        end

        def digest(value)
          Digest::SHA256.hexdigest(JSON.generate(value))
        end

        def fingerprint(path)
          File.file?(path.to_s) ? Digest::SHA256.file(path).hexdigest : nil
        end

        def compiler_identity
          Shellwords
            .split(ENV.fetch('CC', 'cc'))
            .filter_map do |word|
              path =
                if word.include?(File::SEPARATOR)
                  word
                else
                  ENV
                    .fetch('PATH')
                    .split(File::PATH_SEPARATOR)
                    .map { |dir| File.join(dir, word) }
                    .find { |file| File.executable?(file) }
                end
              [File.realpath(path), fingerprint(path)] if path && File.file?(path)
            end
        end
      end
    end
  end
end
