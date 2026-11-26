require 'digest'
require 'fileutils'
require 'shellwords'
require_relative 'native_build'

module Natalie
  class Compiler
    # Resolves `__constant__('NAME', 'int', 'MACRO')` at compile time. All the
    # constants in a file are written into one C program that prints each
    # value (or "undefined" when the macro isn't defined), compiled with the C
    # toolchain, and run once. Results are cached by the program's source and
    # the compiler, so each set is probed once per machine.
    class ConstantProbe
      include NativeBuild::PkgConfig

      ROOT_DIR = File.expand_path('../../..', __dir__)
      CACHE_DIR = File.join(ROOT_DIR, 'build', 'constant_probes')

      SYSTEM_HEADERS = %w[
        fcntl.h
        net/if.h
        netdb.h
        netinet/in.h
        netinet/tcp.h
        stddef.h
        stdio.h
        sys/resource.h
        sys/socket.h
        sys/types.h
        sys/un.h
        sys/wait.h
        syslog.h
        time.h
        unistd.h
      ].freeze

      # Headers built alongside the runtime, included when present.
      VENDORED_HEADERS = { 'zlib/zlib.h' => File.join(ROOT_DIR, 'build', 'zlib', 'zlib.h') }.freeze

      Constant = Struct.new(:name, :type, :macro)

      def initialize(compiler_context)
        @compiler_context = compiler_context
        @files = {}
      end

      # Returns the Integer value for the constant at this call node, or nil
      # when the platform doesn't define it.
      def value_for(file, node)
        constant = self.class.constant_from(node)
        values = (@files[file.path] ||= probe(*constants_in(file.ast)))
        values.fetch(constant.name)
      end

      def self.constant_from(node)
        args = node.arguments&.arguments || []
        unless args.size.between?(2, 3) && args.all? { |arg| arg.is_a?(::Prism::StringNode) }
          raise CompileError, '__constant__ takes a name, a type, and an optional macro, all string literals'
        end

        name, type, macro = args.map(&:unescaped)
        unless ['int', 'unsigned short', 'bigint'].include?(type)
          raise CompileError, "I don't yet know how to handle constant of type #{type.inspect}"
        end

        Constant.new(name, type, macro || name)
      end

      private

      # Returns the file's constants and the preprocessor flags it passes to
      # native code with `__cxx_flags__`, which the probe honors too.
      def constants_in(ast)
        found = []
        flags = []
        pending = [ast]
        until pending.empty?
          node = pending.pop
          next unless node

          if node.is_a?(::Prism::CallNode) && node.receiver.nil?
            found << self.class.constant_from(node) if node.name == :__constant__
            flags.concat(preprocessor_flags(node)) if node.name == :__cxx_flags__
          end
          pending.concat(node.compact_child_nodes)
        end
        [found.uniq(&:name), flags]
      end

      def preprocessor_flags(node)
        (node.arguments&.arguments || [])
          .grep(::Prism::StringNode)
          .flat_map { |arg| Shellwords.split(arg.unescaped) }
          .grep(/\A-[DUI]/)
      end

      def probe(constants, flags)
        flags = [*flags, *native_include_flags]
        source = probe_source(constants)
        key = Digest::SHA256.hexdigest([source, *flags, compiler_identity, RUBY_PLATFORM].join("\0"))
        cached = File.join(CACHE_DIR, "#{key}.txt")
        output = File.file?(cached) ? File.read(cached) : run_probe(source, flags, cached)
        parse(output, constants)
      end

      def probe_source(constants)
        headers = SYSTEM_HEADERS.map { |header| "#include <#{header}>" }
        VENDORED_HEADERS.each { |header, path| headers << "#include \"#{header}\"" if File.file?(path) }
        headers.concat(native_extension_headers)
        lines = ['#define _GNU_SOURCE', '#define _DARWIN_C_SOURCE', *headers, '', 'int main(void) {']
        constants.each do |constant|
          format, cast = constant.type == 'bigint' ? ['%llu', 'unsigned long long'] : ['%lld', 'long long']
          lines << "#ifdef #{constant.macro}"
          lines << "    printf(\"#{constant.name} #{format}\\n\", (#{cast})(#{constant.macro}));"
          lines << '#else'
          lines << "    printf(\"#{constant.name} undefined\\n\");"
          lines << '#endif'
        end
        lines << '    return 0;' << '}' << ''
        lines.join("\n")
      end

      def run_probe(source, flags, cached)
        FileUtils.mkdir_p(CACHE_DIR)
        Dir.mktmpdir('natalie-constant-probe') do |dir|
          c_path = File.join(dir, 'probe.c')
          binary = File.join(dir, 'probe')
          File.write(c_path, source)
          command = [*c_compiler, '-I', File.join(ROOT_DIR, 'build'), *flags, c_path, '-o', binary]
          output = `#{command.shelljoin} 2>&1`
          raise CompileError, "Could not compile the constant probe:\n#{output}" unless $?.success?

          output = `#{binary.shellescape}`
          raise CompileError, 'The constant probe failed to run' unless $?.success?

          temporary = "#{cached}.#{Process.pid}"
          File.write(temporary, output)
          File.rename(temporary, cached)
          output
        end
      end

      def parse(output, constants)
        values =
          output.lines.to_h do |line|
            name, value = line.split(' ', 2)
            value = value.strip
            [name, value == 'undefined' ? nil : Integer(value)]
          end
        missing = constants.map(&:name) - values.keys
        raise CompileError, "The constant probe didn't report #{missing.join(', ')}" unless missing.empty?

        values
      end

      # C headers included by the program's `.cpp` extensions, which define
      # the constants those extensions declare (OpenSSL's, for example). The
      # preprocessor conditionals around them are kept so platform guards
      # still apply. Natalie and C++ standard headers are skipped.
      def native_extension_headers
        @compiler_context
          .fetch(:required_cpp_files, {})
          .keys
          .flat_map do |path|
            File
              .readlines(path, chomp: true)
              .filter_map do |line|
                next line.strip if line.match?(/\A\s*#\s*(if|ifdef|ifndef|elif|else|endif)\b/)

                match = line.match(/\A\s*#\s*include\s*([<"])([^>"]+)[>"]/)
                next unless match

                delimiter, header = match.captures
                next if header.start_with?('natalie') || !header.end_with?('.h')

                if delimiter == '<'
                  "#include <#{header}>"
                else
                  "#include \"#{File.expand_path(header, File.dirname(path))}\""
                end
              end
          end
      end

      # The include and define flags the native sidecar would compile with.
      def native_include_flags
        flags = Shellwords.split(ENV.fetch('NAT_CXX_FLAGS', ''))
        package_compile_flags.each { |package_flags| flags.concat(Shellwords.split(package_flags.to_s)) }
        flags.grep(/\A-[DUI]/)
      end

      def c_compiler
        Shellwords.split(ENV.fetch('CC', 'cc'))
      end

      def compiler_identity
        @compiler_identity ||= `#{c_compiler.shelljoin} --version 2>&1`
      end
    end
  end
end
