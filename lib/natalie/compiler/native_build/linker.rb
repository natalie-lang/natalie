require 'tempfile'
require 'shellwords'
require_relative '../flags'
require_relative './pkg_config'

module Natalie
  class Compiler
    module NativeBuild
      class Linker
        include PkgConfig
        include Flags

        def initialize(in_paths:, out_path:, compiler:, compiler_context:, keep_inputs: false)
          @in_paths = in_paths
          @out_path = out_path
          @compiler = compiler
          @compiler_context = compiler_context
          @keep_inputs = keep_inputs
        end

        def link
          cmd = link_command
          puts cmd if @compiler.debug == 'cc-cmd'
          out = `#{cmd} 2>&1`
          status = $?
          warn out if out.strip != ''
          raise Compiler::CompileError, 'There was an error linking.' unless status.success?
          write_debug_symbols if debug_symbols?
          @in_paths.each { |path| File.unlink(path) } unless @keep_inputs || @compiler.build_dir
        end

        def link_command
          [
            cc,
            LIB_PATHS.map { |path| "-L #{path.shellescape}" }.join(' '),
            shared_link_flags.join(' '),
            *package_link_flags,
            *@in_paths.map(&:shellescape),
            # ELF linkers only search an archive for references already seen.
            @compiler_context[:rubygems_archive]&.shellescape,
            *gem_extensions.keys.map(&:shellescape),
            libraries.join(' '),
            link_flags,
            *(gem_extensions.values.flatten - unnecessary_link_flags).map do |flag|
              resolve_library_flag(flag).shellescape
            end,
            "-o #{@compiler.out_path.shellescape}",
            @compiler.options.fetch(:ld_flags, ENV['NAT_LD_FLAGS']),
          ].compact.join(' ')
        end

        private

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

        def shared_link_flags
          return [] unless @compiler.repl? || @compiler.compilation_type == 'shared-object'

          flags = LIBNAT_AND_REPL_LINK_FLAGS
          flags = flags - ['-Wl,-undefined,dynamic_lookup'] unless DARWIN
          flags
        end

        def link_flags
          flags = []
          flags << SANITIZE_FLAG if @compiler.build == 'sanitized'
          flags += (@compiler_context[:compile_ld_flags] + @compiler_context.fetch(:ld_flags, [])).join(' ').split
          flags -= unnecessary_link_flags
          flags.map { |flag| flag == '-lz' ? resolve_library_flag(flag).shellescape : flag }.join(' ')
        end

        def resolve_library_flag(flag)
          if flag == '-lz' && @compiler.compilation_type == 'executable' && !@compiler.dynamic_linking?
            # The bundled shared zlib uses its configured installation path.
            File.join(BUILD_DIR, 'zlib/libz.a')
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
