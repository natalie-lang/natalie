require 'fileutils'
require 'tmpdir'

module Natalie
  class Compiler
    class CodeMacro
      attr_reader :path

      def initialize(block, path:)
        @block = block
        @path = path
      end

      def expand(arguments, call_path:, options:, load_path:, program_cache: nil)
        @directory ||= Dir.mktmpdir('natalie-macro-')
        program = File.join(@directory, 'macro')
        compile(program, options:, load_path:, program_cache:) unless File.exist?(program)

        input = File.join(@directory, 'arguments')
        output = File.join(@directory, 'expansion')
        File.binwrite(input, Marshal.dump([arguments, call_path]))
        File.unlink(output) if File.exist?(output)
        unless system(program, input, output, out: $stderr) && File.file?(output)
          raise CompileError, 'macro body exited without producing an expansion'
        end

        success, result = Marshal.load(File.binread(output))
        raise CompileError, result unless success

        result
      end

      def close
        FileUtils.remove_entry(@directory) if @directory
      end

      private

      def compile(program, options:, load_path:, program_cache:)
        source = <<~RUBY
          require 'natalie/compiler/macro_call'
          input, output = ARGV
          arguments, call_path = Marshal.load(File.binread(input))
          call = Natalie::MacroCall.new(arguments, path: call_path)
          begin
            expansion = proc #{@block.slice}.call(call)
            result = [true, expansion]
          rescue StandardError => error
            result = [false, "\#{error.class}: \#{error.message}"]
          end
          File.binwrite(output, Marshal.dump(result))
        RUBY
        compiler =
          Compiler.new(
            ast: Natalie::Parser.new(source, @path).ast,
            path: @path,
            options: {
              build: options[:build],
              disable_gems: options[:disable_gems],
              temporary_output: true,
              ld_flags: nil,
            },
          )
        compiler.load_path = load_path
        compiler.out_path = program
        compiler.compile(program_cache:)
        program_cache&.record_native_inputs(compiler.context)
      end
    end
  end
end
