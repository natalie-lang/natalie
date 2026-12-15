# Only loaded by the CLI for compile-and-run. The launcher owns the private
# directory and removes it after the program exits, including on failure.
class Binding
  class EvalCompiler
    def initialize(directory)
      @directory = directory
      @compiler = File.expand_path('../../bin/natalie', __dir__)
      @sequence = 0
      @cache = {}
      @lock = Mutex.new
    end

    def compile(source, file, line, layout)
      key = [source.dup.freeze, source.encoding.name, file.dup.freeze, line, layout]
      @lock.synchronize { @cache[key] ||= compile_library(*key) }
    end

    private

    def compile_library(source, encoding, file, line, layout)
      @sequence += 1
      dir = File.join(@directory, "#{Process.pid}-#{@sequence}")
      Dir.mkdir(dir, 0700)
      File.binwrite(File.join(dir, 'source'), source)
      File.binwrite(File.join(dir, 'file'), file)
      File.binwrite(File.join(dir, 'layout'), layout.join("\0"))
      unless system(@compiler, '--compile-eval', dir, line.to_s, encoding)
        error = File.join(dir, 'syntax-error')
        raise SyntaxError, File.read(error) if File.file?(error)
        raise LoadError, 'could not compile eval source'
      end
      [File.join(dir, 'eval.so'), File.exist?(File.join(dir, 'new-locals'))]
    end
  end

  EVAL_COMPILER =
    EvalCompiler.new(ENV.delete('NAT_EVAL_DIRECTORY') || raise(LoadError, 'runtime eval requires the Natalie launcher'))
  private_constant :EvalCompiler, :EVAL_COMPILER

  def eval(source, filename = nil, lineno = 1)
    source = String.try_convert(source) || raise(TypeError, 'expected String')
    unless filename
      location = caller_locations(1, 1).first
      filename = "(eval at #{location.path}:#{location.lineno})"
    end
    filename = String.try_convert(filename) || raise(TypeError, 'expected filename')
    path, extend_scope = EVAL_COMPILER.compile(source, filename, lineno.to_int, __local_layout)
    __run_eval(path, extend_scope)
  end
end
