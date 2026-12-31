require 'tempfile'
require 'shellwords'
require_relative '../flags'
require_relative './pkg_config'

module Natalie
  class Compiler
    module NativeBuild
      class Linker
        include Flags

        def initialize(in_paths:, out_path:, compiler:, compiler_context:, keep_inputs: false)
          @in_paths = in_paths
          @out_path = out_path
          @compiler = compiler
          @compiler_context = compiler_context
          @keep_inputs = keep_inputs
        end

        def link
          paths = link_inputs
          puts link_command(paths.map(&:shellescape).join(' ')) if @compiler.debug == 'cc-cmd'
          Tempfile.create(%w[natalie-link- .rsp]) do |inputs|
            # Large programs can produce more object paths than fit in a shell command.
            paths.each do |path|
              escaped = path.gsub(/[\\"]/) { |character| "\\#{character}" }
              inputs.puts %("#{escaped}")
            end
            inputs.flush
            cmd = link_command("@#{inputs.path}".shellescape)
            out = `#{cmd} 2>&1`
            status = $?
            warn out if out.strip != ''
            raise Compiler::CompileError, 'There was an error linking.' unless status.success?
          end
          write_debug_symbols if debug_symbols?
          @in_paths.each { |path| File.unlink(path) } unless @keep_inputs || @compiler.build_dir
        end

        private

        def link_command(inputs)
          [
            cc,
            static_link_flags.shelljoin,
            LIB_PATHS.map { |path| "-L #{path.shellescape}" }.join(' '),
            shared_link_flags.join(' '),
            inputs,
            libraries.join(' '),
            link_flags,
            "-o #{@compiler.out_path.shellescape}",
            @compiler.options.fetch(:ld_flags, ENV['NAT_LD_FLAGS']),
          ].compact.join(' ')
        end

        def link_inputs
          # ELF linkers only search an archive for references already seen.
          [*@in_paths, @compiler_context[:rubygems_archive], *gem_extensions.keys].compact
        end

        def gem_extensions
          @compiler_context.fetch(:required_c_archives, {})
        end

        def debug_symbols?
          return false unless DARWIN && @compiler.build != 'release' && !@compiler.repl?

          !@compiler.temporary_output? || %w[gdb lldb].include?(@compiler.debug)
        end

        def write_debug_symbols
          out = `dsymutil #{@out_path.shellescape} 2>&1`
          status = $?
          warn out unless out.strip.empty?
          raise Compiler::CompileError, 'There was an error creating macOS debug symbols.' unless status.success?
        end

        def cc
          ENV['CC'] || 'cc'
        end

        def static_dependencies?
          @compiler.options[:static_executable] || @compiler.options[:static_nolibc]
        end

        def static_link_flags
          return [] if DARWIN || !static_dependencies?

          paths = ENV.fetch('NAT_STATIC_LIBDIRS', '').split(File::PATH_SEPARATOR)
          if @compiler.options[:static_executable]
            paths << ENV['NAT_STATIC_LIBC_DIR'] if ENV['NAT_STATIC_LIBC_DIR']
            mode = '-static'
          else
            mode = '-static-libgcc'
          end
          [mode, *paths.map { |path| "-L#{path}" }]
        end

        def shared_link_flags
          return [] unless @compiler.repl? || @compiler.compilation_type == 'shared-object'

          flags = LIBNAT_AND_REPL_LINK_FLAGS
          flags = flags - ['-Wl,-undefined,dynamic_lookup'] unless DARWIN
          flags
        end

        def link_flags
          shipped_roots = %w[stdlib/lib bundled-gems/extensions].map { |path| File.join(BUILD_DIR, path, '') }
          shipped, external = gem_extensions.partition { |path, _| path.start_with?(*shipped_roots) }
          libraries = PkgConfig.libraries(@compiler_context) + shipped.flat_map(&:last)
          flags = PkgConfig.link_flags(libraries, static: static_dependencies?) + external.flat_map(&:last)
          flags.unshift(SANITIZE_FLAG) if @compiler.build == 'sanitized'
          flags.unshift('-Wl,-no_warn_duplicate_libraries') if DARWIN
          paths = darwin_archive_paths(flags) if DARWIN && @compiler.options[:static_nolibc]
          (flags - unnecessary_link_flags).map { |flag| resolve_library_flag(flag, paths) }.shelljoin
        end

        def darwin_archive_paths(flags)
          paths = ENV.fetch('NAT_STATIC_LIBDIRS', '').split(File::PATH_SEPARATOR) + LIB_PATHS
          flags.each_with_index do |flag, index|
            next unless flag.start_with?('-L')

            paths << (flag == '-L' ? flags[index + 1] : flag[2..])
          end
          paths.compact + ENV.fetch('LIBRARY_PATH', '').split(File::PATH_SEPARATOR)
        end

        DARWIN_SYSTEM_FLAGS = %w[-lSystem -lc++ -lobjc -liconv -lncurses -lc -lm -lresolv -lutil].freeze

        def darwin_archive(flag, paths)
          return flag if DARWIN_SYSTEM_FLAGS.include?(flag)

          archive = "lib#{flag[2..]}.a"
          paths.each do |path|
            file = File.join(path, archive)
            return file if File.file?(file)
          end
          raise CompileError, "Cannot locate #{archive} for --static-nolibc in #{paths.join(', ')}"
        end

        # Leave glibc and its companion libraries to the system linker.
        GLIBC_FLAGS = %w[-lc -lm -lmvec -ldl -lpthread -lrt -lresolv -lanl -lutil].freeze

        def resolve_library_flag(flag, paths)
          if flag == '-lz' && @compiler.compilation_type == 'executable' && !@compiler.dynamic_linking?
            # The bundled shared zlib uses its configured installation path.
            File.join(BUILD_DIR, 'zlib/libz.a')
          elsif @compiler.options[:static_nolibc] && flag.start_with?('-l') && !flag.start_with?('-l:')
            return darwin_archive(flag, paths) if DARWIN
            return flag if GLIBC_FLAGS.include?(flag)

            # Search the normal -L paths for the archive without changing
            # linker state for subsequent system libraries.
            "-l:lib#{flag[2..]}.a"
          else
            flag
          end
        end

        def libraries
          if @compiler.repl? || @compiler.compilation_type == 'shared-object'
            []
          elsif @compiler.dynamic_linking?
            LIBRARIES_FOR_DYNAMIC_LINKING
          else
            LIBRARIES_FOR_STATIC_LINKING
          end
        end

        def unnecessary_link_flags
          return %w[-ldl -lpthread] if DARWIN
          OPENBSD ? ['-ldl'] : []
        end
      end
    end
  end
end
