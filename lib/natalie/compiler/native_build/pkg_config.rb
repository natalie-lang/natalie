require 'shellwords'
require_relative '../compile_error'
require_relative '../../layout'

module Natalie
  class Compiler
    module NativeBuild
      module PkgConfig
        OPENSSL = 'openssl >= 3.0 openssl < 4.0'.freeze
        PACKAGES = { OPENSSL => %w[-lssl -lcrypto], 'libffi' => %w[-lffi], 'yaml-0.1' => %w[-lyaml] }.freeze

        def self.libraries(context)
          (context.fetch(:compile_ld_flags, []) + context.fetch(:ld_flags, [])).flat_map do |flags|
            Shellwords.split(flags)
          end
        end

        def self.compile_flags(libraries)
          PACKAGES.flat_map { |package, flags| (flags & libraries).empty? ? [] : query(package, '--cflags') }
        end

        def self.link_flags(libraries, static: false)
          expanded = {}
          flags =
            libraries.flat_map do |flag|
              package = PACKAGES.find { |_, flags| flags.include?(flag) }&.first
              next flag unless package
              next [] if expanded[package]

              expanded[package] = true
              query(package, '--libs', static: static)
            end
          return flags if expanded.empty? || !File.directory?(Layout::NATIVE_DIR)

          return "-L#{Layout::NATIVE_DIR}", *flags if static

          ["-L#{Layout::NATIVE_DIR}", '-Xlinker', '-rpath', '-Xlinker', Layout::NATIVE_DIR, *flags]
        end

        def self.query(package, option, split: true, static: false)
          if File.directory?(Layout::NATIVE_DIR)
            return '-I', File.join(Layout::NATIVE_DIR, 'include') if option == '--cflags'

            return PACKAGES.fetch(package)
          end

          tool = ENV.fetch('PKG_CONFIG', 'pkg-config')
          result = `#{[tool, ('--static' if static), option, package].compact.shelljoin} 2>&1`.strip
          return split ? Shellwords.split(result) : result if $?.success?

          default_paths = `#{[tool, '--variable=pc_path', 'pkg-config'].shelljoin} 2>/dev/null`.strip
          paths = [ENV['PKG_CONFIG_PATH'], ENV['PKG_CONFIG_LIBDIR'] || default_paths].compact
            .reject(&:empty?)
            .join(File::PATH_SEPARATOR)
          location = paths.empty? ? "PATH=#{ENV['PATH']}" : paths
          raise CompileError,
                "Cannot discover #{package.inspect} with #{tool.inspect}. Searched #{location}.\n#{result}"
        end
      end
    end
  end
end
