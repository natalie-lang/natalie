if RUBY_ENGINE != 'natalie' && ENV.fetch('DEBUG', false)
  Kernel.require 'bundler/inline'

  gemfile do
    source 'https://rubygems.org'
    gem 'debug', '1.6.2'
  end
end

require 'optparse'
require 'tempfile'
require 'fileutils'

require_relative '../natalie'
require_relative 'compiler/eval'
require_relative 'compiler/native_build'
require_relative 'compiler/backends/llvm_backend/object_cache'

class Natalie::CLI
  def self.run(argv = ARGV)
    build_mode_path = File.join(Natalie::Layout::ROOT, '.build')
    build_setting = File.exist?(build_mode_path) ? File.read(build_mode_path).strip : 'release'
    if argv.first == '--compile-eval'
      return Natalie::Compiler.compile_eval(argv.fetch(1), Integer(argv.fetch(2)), argv.fetch(3), build_setting)
    end

    options = { load_path: [], require: [], execute: [], profile: false }
    parser =
      OptionParser.new do |opts|
        opts.banner = 'Usage: natalie [options] file.rb'

        opts.program_name = 'Natalie'
        opts.version = '0.1'
        opts.version += NATALIE_BUILD_INFO if defined?(NATALIE_BUILD_INFO)

        opts.on(
          '-d [type]',
          '--debug [type]',
          'Show debug output (specify option below)',
          'p1, p2, p3, p4: print compiler pass output',
          'code: print generated LLVM IR and native extension source',
          'S: print generated assembly',
          'cc-cmd: print the compiler command',
          'callgrind: run with Valgrind and create a profile',
          'strace: run under strace',
          'gdb, lldb: run under the debugger',
        ) do |type|
          case type
          when nil, 'code', 'c', 'cpp', 'c++'
            options[:debug] = 'code'
          when /^p\d/, 'S', 'cc-cmd', 'callgrind', 'strace'
            options[:debug] = type
          when 'gdb', 'lldb'
            options[:debug] = type
            options[:keep_source] = true
          else
            puts "Unrecognized -d argument: #{type.inspect}"
            exit 1
          end
          options[:expecting_script] = true
        end

        opts.on('-e one-line-script', 'Execute one-line script') { |e| options[:execute] << e }

        opts.on('--emit-llvm', 'Print LLVM IR without compiling') do
          options[:emit_llvm] = true
          options[:expecting_script] = true
        end

        opts.on(
          '--profile-compiler format',
          'Run the compiler and gather a profile (must specify format of "text", "json", "graphviz", etc.)',
        ) do |format|
          options[:profile] = :compiler
          options[:profile_format] = format
          options[:expecting_script] = true
        end

        opts.on('--profile-app', 'Run the application and gather a profile with Trace Event Format') do |type|
          options[:profile] = :app
          options[:expecting_script] = true
        end

        opts.on('--ast', 'Show AST rather than compiling') { options[:ast] = true }

        opts.on('-c path', '--compile path', 'Compile to binary but do not execute') do |path|
          options[:compile] = path
          options[:expecting_script] = true
        end

        opts.on('--static', 'Link the executable statically (Linux only, requires -c)') do
          options[:static_executable] = true
        end

        opts.on('--static-nolibc', 'Link third-party libraries statically (Linux and macOS, requires -c)') do
          options[:static_nolibc] = true
        end

        opts.on('-r library', 'Require the library before executing your script') do |library|
          options[:require] << library
        end

        opts.on('--disable-gems', 'Skip automatic activation of installed gems') { options[:disable_gems] = true }
        opts.on('--defer-runtime-eval-errors', 'With -c, report unsupported eval calls only if executed') do
          options[:defer_runtime_eval_errors] = true
        end

        opts.on('--precompile-gem=DIR', 'Write reusable objects for an installed gem') do |path|
          options[:precompile_gem] = path
          options[:expecting_script] = true
        end

        opts.on('--precompile-rubygems=DIR', 'Build the shipped RubyGems cache') do |path|
          options.merge!(precompile_rubygems: true, build_dir: path, require: ['rubygems'], execute: ['nil'])
        end

        opts.on('-I path', 'Specify $LOAD_PATH directory (may be used more than once)') do |value|
          value.split(':').each { |p| options[:load_path].unshift(p) }
        end

        opts.on('--cache-info', 'Show automatic native object cache usage') do
          cache = Natalie::Compiler::LlvmBackend::ObjectCache.open
          abort 'Native object cache unavailable' unless cache
          puts cache.info
          exit
        end
        opts.on('--clear-cache', 'Remove automatically cached native objects') do
          cache = Natalie::Compiler::LlvmBackend::ObjectCache.open
          abort 'Native object cache unavailable' unless cache
          cache.clear
          exit
        end
        opts.on('--no-cache', 'Disable automatic native object caching') { ENV['NAT_NO_CACHE'] = '1' }
        opts.on('--build-dir[=DIR]', 'Setup build directory and compile files separately') do |path|
          options[:build_dir] = path || true
        end

        opts.on('--build-quietly', "Don't print any output during build (unless there is an error)") do
          options[:build_quietly] = true
        end

        opts.on('--compilation-type=TYPE', 'One of "executable" (default), "object", or "shared-object"') do |type|
          unless %w[executable object shared-object].include?(type)
            puts "Unrecognized --compilation-type: #{type.inspect}"
            puts "Must be one of 'executable', 'object', or 'shared-object'"
            exit 1
          end
          options[:compilation_type] = type
        end

        opts.on('--keep-source', 'Keep intermediate generated source files') { options[:keep_source] = true }

        opts.on('--log-load-error', 'Log a message when natalie cannot load a required file') do
          options[:log_load_error] = true
        end

        opts.on('--print-objects', 'Disabled GC and prints all allocated objects on program termination') do
          options[:print_objects] = true
        end

        opts.on('-W[LEVEL]', %w[0 1 2], 'Set warning level (0, 1, or 2)') do |level|
          options[:warnings] = { '0' => nil, '1' => false, '2' => true }.fetch(level, true)
        end
        opts.on('-w', 'Turn on verbose mode / warnings') { options[:warnings] = true }

        opts.on('--enable-frozen-string-literal', 'Freeze all string literals (default: disabled)') do
          options[:frozen_string_literal] = true
        end

        opts.on('--enable=FEATURE', %w[frozen-string-literal], 'Enable frozen-string-literal') do
          options[:frozen_string_literal] = true
        end

        opts.on('--disable-frozen-string-literal') { options[:frozen_string_literal] = false }

        opts.on('-h', '--help', 'Show this help') do
          puts opts
          exit
        end

        opts.on('-v', '--version', 'Show the Natalie version') do
          puts "#{opts.program_name} #{opts.version}"
          exit
        end
      end

    positional = []
    parser.order!(argv) do |argument|
      parser.terminate(argument) if File.exist?(argument)
      positional << argument
    end
    argv.unshift(*positional)

    if options[:static_executable] || options[:static_nolibc]
      if options[:static_executable] && options[:static_nolibc]
        abort '--static and --static-nolibc are mutually exclusive'
      end
      flag = options[:static_executable] ? '--static' : '--static-nolibc'
      unless RUBY_PLATFORM.include?('linux')
        abort '--static is only supported on Linux' if options[:static_executable]
        abort '--static-nolibc is only supported on Linux and macOS' unless RUBY_PLATFORM.include?('darwin')
      end
      unless options[:compile] && options.fetch(:compilation_type, 'executable') == 'executable'
        abort "#{flag} requires -c or --compile with executable output"
      end
    end

    options[:build] = build_setting
    new(options, argv).run
  rescue Natalie::Compiler::CompileError => e
    abort e.message
  end

  def initialize(options, argv)
    @options = options
    @argv = argv
  end

  attr_reader :options, :source_path, :code

  def run
    load_code
    if @repl && Natalie::Layout::PREFIX
      # Reuse the installed compiler and its LLVM bindings in the REPL.
      require_relative 'repl'
      $VERBOSE = options[:warnings] if options.key?(:warnings)
      Natalie.run_repl(options)
    elsif options[:ast]
      require 'pp'
      pp parser.ast
    elsif options[:emit_llvm]
      puts compiler.backend.ir
    elsif options[:precompile_gem]
      compiler.backend.precompile_gem(options[:precompile_gem])
    elsif options[:precompile_rubygems]
      compiler.backend.precompile_rubygems
    elsif options[:compile]
      compiler.out_path = options[:compile]
      compiler.compile
    elsif options[:debug] == 'code'
      paths = compiler.write_files_for_debugging
      print_generated_sources(paths)
    elsif options[:debug] == 'S'
      show_assembly
    else
      compile_and_run
    end
    if @run_result
      if @run_result.signaled?
        signal = @run_result.termsig
        begin
          Signal.trap(signal, 'SYSTEM_DEFAULT')
        rescue ArgumentError, Errno::EINVAL
          # Some signals, including SIGKILL, cannot be trapped.
        end
        Process.kill(signal, Process.pid)
      end
      exit @run_result.exitstatus || 1
    end
  end

  private

  def compile_and_run
    out = Tempfile.create("natalie#{extension}")
    out.close
    # Pass dumps exit successfully without producing an executable.
    return temporary_compiler(out.path).compile if %w[p1 p2 p3 p4].include?(options[:debug])

    options[:require].unshift(File.join(Natalie::Layout::LIB_DIR, 'natalie/runtime_eval.rb'))
    case options[:debug]
    when 'gdb', 'lldb', 'strace'
      temporary_compiler(out.path).compile
      flags = options[:debug] == 'gdb' ? %w[-x test/gdb-signals.gdb] : []
      system(options[:debug], *flags, out.path)
      @run_result = $?
    when 'callgrind'
      callgrind_out = Tempfile.create('callgrind.out')
      callgrind_out.close
      temporary_compiler(out.path).compile
      system('valgrind', '--tool=callgrind', "--callgrind-out-file=#{callgrind_out.path}", out.path, *@argv)
      puts 'Callgrind output written to:', callgrind_out.path
      if (binary = ENV['CALLGRIND_RUN'])
        # examples: kcachegrind, callgrind_annotate
        exec(binary, callgrind_out.path)
      end
    else
      if options[:profile] == :compiler
        temporary_compiler(out.path)
        profile_compiler
      else
        # Keep the launcher small while it waits for the application and owns
        # its temporary files. Reap the compiler before starting the program.
        pid =
          Process.fork do
            temporary_compiler(out.path)
            compiler.options[:dynamic_linking] = true
            compiler.compile_cached(code)
          rescue Natalie::Compiler::CompileError => e
            abort e.message
          end
        Process.wait(pid)
        @run_result = $?
        run_temp_and_wait(out.path) if @run_result.success?
      end
    end
  ensure
    if out
      File.unlink(out.path) if File.exist?(out.path)
      FileUtils.rm_rf("#{out.path}.dSYM") if File.directory?("#{out.path}.dSYM")
    end
  end

  def temporary_compiler(path)
    compiler.out_path = path
    compiler.options[:temporary_output] = true
    compiler.profile_app! if options[:profile] == :app
    compiler.print_objects! if options[:print_objects]
    compiler
  end

  def run_temp_and_wait(path)
    var_name = RbConfig::CONFIG['LIBPATHENV']
    env = { var_name => Natalie::Compiler::NativeBuild::LIB_PATHS.join(':') }
    env['NAT_INSTALL_PREFIX'] = Natalie::Layout::PREFIX if Natalie::Layout::PREFIX
    Dir.mktmpdir('natalie-eval-') do |dir|
      env['NAT_EVAL_DIRECTORY'] = dir
      pid = spawn(env, path, *@argv)
      Process.wait(pid)
      @run_result = $?
    end
  end

  def show_assembly
    print_generated_sources(compiler.write_assembly_files)
  end

  def load_code
    if options[:execute].any?
      @source_path = '-e'
      @code = options[:execute].join("\n").gsub(/\\n/, "\n")
    elsif @argv.any?
      @source_path = @argv.shift
      @code = File.read(source_path)
    elsif options[:expecting_script]
      raise 'Expected a Ruby script, but none was given.'
    else
      @repl = true
      @source_path = File.join(Natalie::Layout::LIB_DIR, 'natalie/repl.rb')
      @code = File.read(source_path)
    end
  end

  def extension
    if RUBY_PLATFORM =~ /msys/
      '.exe'
    else
      ''
    end
  end

  def compiler
    return @compiler if @compiler

    ast = prepend_to_ast(parser.ast, build_preamble_nodes)
    encoding = parser.encoding
    warnings = parser.warnings
    data_loc = parser.data_loc
    @compiler =
      Natalie::Compiler
        .new(ast:, path: source_path, encoding:, warnings:, data_loc:, options: options)
        .tap { |c| c.load_path = options[:load_path] }
  end

  # Prepend AST nodes (for -r requires and -w $VERBOSE) to the program's
  # statements instead of injecting source text, so line numbers and magic
  # comments in the original source are preserved.
  def prepend_to_ast(ast, nodes)
    return ast if nodes.empty?
    return ast unless ast.is_a?(Prism::ProgramNode)

    stmts = ast.statements
    new_stmts =
      if stmts
        Prism::StatementsNode.new(nil, nil, stmts.location, 0, nodes + stmts.body)
      else
        Prism::StatementsNode.new(nil, nil, ast.location, 0, nodes)
      end
    Prism::ProgramNode.new(nil, nil, ast.location, 0, ast.locals, new_stmts)
  end

  def build_preamble_nodes
    loc = parser.ast.location
    nodes = options[:require].map { |lib| build_require_node(lib, loc) }
    nodes << build_verbose_node(loc) if options.key?(:warnings)
    nodes
  end

  def build_require_node(lib, location)
    Prism.call_node(
      receiver: nil,
      name: :require,
      location: location,
      arguments: [Prism.string_node(unescaped: lib, location: location)],
    )
  end

  def build_verbose_node(location)
    value =
      case options[:warnings]
      when nil
        Prism.nil_node(location: location)
      when false
        Prism.false_node(location: location)
      else
        Prism.true_node(location: location)
      end
    Prism::GlobalVariableWriteNode.new(nil, nil, location, 0, :$VERBOSE, location, value, location)
  end

  def parser
    @parser ||= Natalie::Parser.new(code, source_path)
  end

  def print_generated_sources(paths)
    if ENV['DO_NOT_PRINT_SOURCE_PATH']
      paths.each { |path| puts File.read(path) }
    elsif system('which bat 2>&1 >/dev/null')
      system('bat', *paths)
    elsif system('which batcat 2>&1 >/dev/null')
      system('batcat', *paths)
    else
      paths.each do |path|
        puts
        puts '=' * 80
        puts path
        puts '-' * 80
        puts File.read(path)
      end
    end
  end

  def profile_compiler
    require 'stackprof'
    profile = StackProf.run(mode: :wall, raw: true) { compiler.compile }
    report = StackProf::Report.new(profile)
    report.send("print_#{options[:profile_format]}")
  end
end
