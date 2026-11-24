require_relative '../support/compiler_test_helper'

class CompilerTest < Minitest::Test
  include CompilerTestHelper

  def run_cli(*args, env: {}, chdir: ROOT)
    Open3.capture3(env, NAT_BINARY, *args, chdir:)
  end

  def assert_program(code, expected)
    stdout, stderr, status = run_cli('-e', code)
    assert status.success?, stderr
    assert_equal expected, stdout
    assert_empty stderr
  end

  def test_cli_and_compiler_api_use_llvm_by_default
    parser = Natalie::Parser.new('42', '-e')
    compiler = Natalie::Compiler.new(ast: parser.ast, path: '-e')
    assert_instance_of Natalie::Compiler::LlvmBackend, compiler.backend
    stdout, stderr, status = run_cli('-d', 'code', '-e', '42')
    assert status.success?, stderr
    assert_includes stdout, 'define i64 @nat_llvm_eval'
    refute_includes stdout, '#include'
  end

  def test_retired_cpp_backend_is_rejected
    _, stderr, status = run_cli('--backend=cpp', '-e', '42')
    refute status.success?
    assert_includes stderr, 'Unknown backend: cpp'
  end

  def test_uncaptured_locals_do_not_call_environment_accessors
    stdout, stderr, status = run_cli('--emit-llvm', '-e', 'value = 41; value += 1; p value')
    assert status.success?, stderr
    refute_match(/call (?:void|i64) @nat_llvm_var_(?:get|set)\(/, stdout)

    stdout, stderr, status = run_cli('--emit-llvm', '-e', 'value = 1; reader = -> { value }; p reader.call')
    assert status.success?, stderr
    assert_match(/call i64 @nat_llvm_var_get\(/, stdout)
    assert_match(/call void @nat_llvm_var_set\(/, stdout)
  end

  def test_release_locals_keep_gc_roots_and_share_callback_updates
    code = <<~RUBY
      def ordinary(argument)
        value = String.new('first')
        pair = [value, value = String.new('second'), GC.start]
        [pair[0], pair[1], value, argument]
      end
      def shared
        value = 1
        reader = -> { value += 1 }
        GC.start
        [reader.call, value]
      end
      def callback_local
        value = :before
        begin
          value = :body
          raise 'failure'
        rescue
          value = :rescue
        ensure
          value = :ensure
        end
        value
      end
      def loop_local
        value = 0
        while value < 3
          value += 1
        end
        value
      end
      def nil_local
        value = 'ignored' if false
        GC.start
        value
      end
      p [ordinary(7), shared, callback_local, loop_local, nil_local]
    RUBY
    Dir.mktmpdir('natalie-release-locals') do |dir|
      executable = File.join(dir, 'program')
      driver = <<~RUBY
        require #{File.join(ROOT, 'lib/natalie').inspect}
        parser = Natalie::Parser.new(#{code.inspect}, '-e')
        compiler = Natalie::Compiler.new(ast: parser.ast, path: '-e', options: { build: 'release' })
        compiler.out_path = #{executable.inspect}
        compiler.compile
      RUBY
      stdout, stderr, status = Open3.capture3(RbConfig.ruby, '-e', driver, chdir: ROOT)
      assert status.success?, stdout + stderr
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "[[\"first\", \"second\", \"second\", 7], [2, 2], :ensure, 3, nil]\n", stdout
      assert_empty stderr
    end
  end

  def test_release_optimization_preserves_gc_roots_and_ensured_returns
    Dir.mktmpdir('natalie-llvm-release') do |dir|
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, <<~RUBY)
        require 'natalie/inline'
        class OptimizedNative
          __define_method__ :answer, [], 'return Value::integer(42);'
        end
      RUBY
      code = <<~RUBY
        require #{dependency.inspect}
        def build_reader
          captured = Array.new(100) { |i| "value-\#{i}" }
          begin
            return -> { [captured.first, captured.last, OptimizedNative.new.answer] }
          ensure
            GC.start
          end
        end
        reader = build_reader
        10.times do
          Array.new(100) { 'garbage' * 100 }
          GC.start
        end
        p reader.call
        begin
          raise 'expected'
        rescue => e
          puts e.message
        ensure
          puts :ensured
        end
      RUBY
      source = File.join(dir, 'program.rb')
      File.write(source, code)
      executable = File.join(dir, 'program')
      [nil, File.join(dir, 'cache')].each do |cache|
        driver = <<~RUBY
          require #{File.join(ROOT, 'lib/natalie').inspect}
          parser = Natalie::Parser.new(File.read(#{source.inspect}), #{source.inspect})
          options = { build: 'release', build_dir: #{cache.inspect}, build_quietly: true }
          compiler = Natalie::Compiler.new(ast: parser.ast, path: #{source.inspect}, options: options)
          compiler.out_path = #{executable.inspect}
          compiler.compile
        RUBY
        stdout, stderr, status = Open3.capture3(RbConfig.ruby, '-e', driver, chdir: ROOT)
        assert status.success?, stdout + stderr
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "[\"value-0\", \"value-99\", 42]\nexpected\nensured\n", stdout
        assert_empty stderr
      end
    end
  end

  def test_missing_llvm_library_reports_a_compile_error
    stdout, stderr, status = run_cli('-e', 'puts 42', env: { 'NAT_LLVM_LIBRARY' => '/missing/LLVM' })
    assert_equal 1, status.exitstatus
    assert_empty stdout
    assert_includes stderr, 'Cannot load LLVM:'
    assert_includes stderr, 'NAT_LLVM_LIBRARY'
    refute_includes stderr, 'terminate called'
  end

  def test_module_function_preserves_closures_and_parameter_metadata
    assert_program(<<~'RUBY', "[42, 43]\n[[:req, :value], [:key, :increment]]\n")
      module Example
        offset = 40
        define_method(:calculate) { |value, increment: 1| offset + value + increment }
        module_function :calculate
        class << self
          alias result calculate
        end
      end
      GC.start
      p [Example.calculate(1), Example.result(1, increment: 2)]
      p Example.method(:calculate).parameters
    RUBY
  end

  def test_checked_type_bodies_propagate_throw_through_nested_definitions
    code = <<~'RUBY'
      result = catch(:done) do
        module CheckedScope
          TOKEN = :payload
          begin
            class Nested
              begin
                class << self
                  begin
                    throw :done, TOKEN
                  ensure
                    puts :singleton_cleanup
                  end
                end
              ensure
                puts :class_cleanup
              end
            end
          ensure
            puts :module_cleanup
          end
        end
      end
      p result
      body_value = class CheckedScope::Nested
        :reopened
      end
      p body_value
    RUBY
    assert_program(code, "singleton_cleanup\nclass_cleanup\nmodule_cleanup\n:payload\n:reopened\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_declare_type_checked'
    assert_includes ir, 'call i32 @nat_llvm_with_singleton_checked'
  end

  def test_class_and_module_initializers_run_blocks_and_propagate_exits
    assert_program(<<~RUBY, "[true, true]\n[true, true]\n[:ensured, :exited]\n[:ensured, :exited]\n")
      parent = Class.new
      klass = Class.new(parent) do |receiver|
        GC.start
        p [equal?(receiver), superclass.equal?(parent)]
        :ignored
      end
      mod = Module.new do |receiver|
        GC.start
        @initialized = equal?(receiver)
        :ignored
      end
      p [klass.superclass.equal?(parent), mod.instance_variable_get(:@initialized)]

      [Class, Module].each do |type|
        events = []
        result = catch(:initializer_exit) do
          type.new do
            begin
              throw :initializer_exit, :exited
            ensure
              events << :ensured
            end
          end
        end
        p events << result
      end
    RUBY
  end

  def test_instance_evaluation_rebinds_only_the_invoked_block_and_forwards_keywords
    assert_program(<<~RUBY, "[true, true]\n[:positional, :keyword, true]\n[:ensured, :exited]\ntrue\n")
      captured = self
      receiver = Object.new
      block = proc do |argument, key: nil|
        if equal?(receiver)
          GC.start
          key ? [argument, key, block.call] : [argument.equal?(receiver), block.call]
        else
          equal?(captured)
        end
      end
      p receiver.instance_eval(&block)
      p receiver.instance_exec(:positional, key: :keyword, &block)
      events = []
      result = catch(:finished) do
        receiver.instance_eval do
          begin
            throw :finished, :exited
          ensure
            events << :ensured
          end
        end
      end
      p events << result
      p block.call
    RUBY
  end

  def test_instance_evaluation_scope_does_not_leak_from_a_suspended_fiber
    assert_program(<<~RUBY, "[true, :inside]\n")
      receiver = Object.new
      paused = Fiber.new do
        receiver.instance_eval do
          Fiber.yield
          def inside
            :inside
          end
        end
      end
      paused.resume
      GC.start
      def outside_instance_evaluation
      end
      paused.resume
      p [Object.private_instance_methods(false).include?(:outside_instance_evaluation), receiver.inside]
    RUBY
  end

  def test_module_evaluation_preserves_the_reused_block_and_forwards_arguments
    assert_program(<<~RUBY, "[true, true, true, true]\n[true, :positional, :keyword]\n:target\n")
      module EvaluationSource
        VALUE = :lexical
        BLOCK = proc { [self, VALUE, Module.nesting] }
      end
      class EvaluationTarget
        VALUE = :target
      end

      block = EvaluationSource::BLOCK
      within_target = [EvaluationTarget, :lexical, [EvaluationSource]]
      captured = [EvaluationSource, :lexical, [EvaluationSource]]
      p [
        EvaluationTarget.class_eval(&block) == within_target,
        block.call == captured,
        EvaluationTarget.module_exec(&block) == within_target,
        block.call == captured
      ]
      p EvaluationTarget.class_exec(:positional, key: :keyword) { |arg, key:|
        [equal?(EvaluationTarget), arg, key]
      }
      p EvaluationTarget.module_eval("VALUE")
    RUBY
  end

  def test_module_evaluation_restores_method_defaults_after_checked_exits
    assert_program(
      <<~RUBY,
      class EvaluationVisibility
        private
        module_eval { def eval_public; end }
        module_exec { def exec_public; end }
        def outer_private; end
      end
      p EvaluationVisibility.public_instance_methods(false).sort
      p EvaluationVisibility.private_instance_methods(false).sort

      [:module_eval, :module_exec].each do |operation|
        target = Class.new
        catch(:finished) do
          target.send(operation) do
            private
            def hidden; end
            throw :finished
          end
        end
        target.send(:define_method, :visible) {}
        p [target.private_instance_methods(false).sort, target.public_instance_methods(false).sort]
      end
    RUBY
      "[:eval_public, :exec_public]\n[:outer_private]\n[[:hidden], [:visible]]\n[[:hidden], [:visible]]\n",
    )
  end

  def test_module_evaluation_keeps_method_defaults_on_the_current_fiber
    assert_program(<<~RUBY, "[[:inside], [:nested, :outside]]\n[[:inside], [:nested, :outside]]\n")
      [:module_eval, :module_exec].each do |operation|
        target = Class.new
        paused = Fiber.new do
          target.send(operation) do
            private
            Fiber.yield
            target.module_eval { def nested; end }
            def inside; end
          end
        end
        paused.resume
        GC.start
        target.send(:define_method, :outside) {}
        paused.resume
        p [target.private_instance_methods(false).sort, target.public_instance_methods(false).sort]
      end
    RUBY
  end

  def test_singleton_class_operations_preserve_frozen_state_and_checked_exits
    assert_program(
      <<~RUBY,
      type = Class.new do
        def inspect
          GC.start
          "receiver"
        end
      end
      receiver = type.new.freeze
      singleton = receiver.singleton_class
      p [singleton.frozen?, singleton.superclass.equal?(type), singleton.equal?(receiver.singleton_class)]

      operations = [
        -> { :immediate.singleton_class },
        -> { class << :immediate; raise "unexpected class body"; end },
        -> { number = 7; def number.marker; end }
      ]
      p operations.map { |operation|
        events = []
        begin
          begin
            operation.call
          ensure
            events << :ensured
          end
        rescue TypeError
          events << :type_error
        end
        events
      }
    RUBY
      "[true, true, true]\n[[:ensured, :type_error], [:ensured, :type_error], [:ensured, :type_error]]\n",
    )
  end

  def test_subclasses_preserve_deep_singleton_chains_and_instance_types
    assert_program(
      <<~RUBY,
      class SubclassChainParent < String
        def self.inherited_method = :class_method
      end
      parent_singleton = SubclassChainParent.singleton_class
      parent_metaclass = parent_singleton.singleton_class

      class SubclassChainChild < SubclassChainParent
      end
      anonymous = Class.new(SubclassChainParent)
      child_singleton = SubclassChainChild.singleton_class
      child_metaclass = child_singleton.singleton_class
      GC.start

      p [
        child_singleton.superclass.equal?(parent_singleton),
        child_metaclass.superclass.equal?(parent_metaclass),
        SubclassChainChild.inherited_method,
        child_metaclass.inspect,
        SubclassChainChild.new("contents").to_s
      ]
      p [
        anonymous.name.nil?,
        anonymous.singleton_class.superclass.equal?(parent_singleton),
        anonymous.singleton_class.singleton_class.superclass.equal?(parent_metaclass)
      ]
    RUBY
      "[true, true, :class_method, \"#<Class:#<Class:SubclassChainChild>>\", \"contents\"]\n[true, true, true]\n",
    )
  end

  def test_singleton_class_traces_its_attached_class
    assert_program(<<~RUBY, "[true, \"retained\"]\n")
      def build_singleton
        owner = Class.new(String)
        owner.class_variable_set(:@@answer, "retained")
        singleton = owner.singleton_class
        owner = nil
        singleton
      end

      singleton = build_singleton
      # Reuse stack frames before forcing a conservative collection.
      40.times { Class.new(String) }
      GC.start
      p [singleton.singleton_class?, singleton.class_variable_get(:@@answer)]
    RUBY
  end

  def test_class_and_module_initializers_keep_a_reused_proc_receiver
    assert_program(<<~RUBY, "[true, true, true, true, true, :exited, true]\n")
      outer = self
      checks = []
      exit_early = false
      initializer = proc do |receiver|
        if receiver
          checks << equal?(receiver)
          checks << initializer.call
          throw :initializer_exit, :exited if exit_early
        else
          equal?(outer)
        end
      end

      Class.new(&initializer)
      checks << initializer.call
      exit_early = true
      checks << catch(:initializer_exit) { Module.new(&initializer) }
      checks << initializer.call
      p checks
    RUBY
  end

  def test_type_declarations_reopen_autoloaded_types_and_propagate_load_exits
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      klass = File.join(dir, 'class.rb')
      mod = File.join(dir, 'module.rb')
      interrupted = File.join(dir, 'interrupted.rb')
      File.write(klass, <<~RUBY)
        class LazyDefinitions::LoadedClass < DefinitionParent
          def from_file
            :class
          end
        end
      RUBY
      File.write(mod, <<~RUBY)
        module LazyDefinitions::LoadedModule
          def self.from_file
            :module
          end
        end
      RUBY
      File.write(interrupted, 'throw :definition_exit, :from_autoload')
      assert_program(<<~RUBY, "[:class, :module, true]\n:from_autoload\ntrue\n")
        class DefinitionParent; end
        module LazyDefinitions
          autoload :LoadedClass, #{klass.inspect}
          autoload :LoadedModule, #{mod.inspect}
          autoload :Interrupted, #{interrupted.inspect}
        end
        class LazyDefinitions::LoadedClass < DefinitionParent
          def self.reopened?
            true
          end
        end
        module LazyDefinitions::LoadedModule
          GC.start
        end
        p [LazyDefinitions::LoadedClass.new.from_file, LazyDefinitions::LoadedModule.from_file,
           LazyDefinitions::LoadedClass.reopened?]

        p catch(:definition_exit) {
          class LazyDefinitions::Interrupted
            raise 'unexpected class body'
          end
        }
        p LazyDefinitions.autoload?(:Interrupted) == #{interrupted.inspect}
      RUBY
    end
  end

  def test_discovers_llvm_through_llvm_config
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    library = Natalie::Compiler::LlvmBackend::Native.new.send(:library)
    skip 'A library file is needed for llvm-config discovery' unless File.file?(library)
    Dir.mktmpdir('natalie-llvm-config') do |dir|
      File.symlink(
        File.realpath(library),
        File.join(dir, RUBY_PLATFORM.include?('darwin') ? 'libLLVM.dylib' : 'libLLVM.so'),
      )
      config = File.join(dir, 'llvm-config')
      File.write(config, "#!/bin/sh\nprintf '%s\\n' #{dir.shellescape}\n")
      File.chmod(0755, config)
      stdout, stderr, status =
        run_cli('-e', 'puts 42', env: { 'NAT_LLVM_LIBRARY' => nil, 'PATH' => "#{dir}:#{ENV.fetch('PATH')}" })
      assert status.success?, stderr
      assert_equal "42\n", stdout
      assert_empty stderr
    end
  end

  def test_gc_roots_survive_repeated_collections
    assert_program(
      'a = ["persistent" * 20]; i = 0; while i < 100; temporary = "x" * 1000; GC.start; i = i + 1; end; puts a[0].size; puts temporary.size',
      "200\n1000\n",
    )
  end

  def test_frozen_strings
    stdout, stderr, status = run_cli('--enable-frozen-string-literal', '-e', 'p "hello".frozen?')
    assert status.success?, stderr
    assert_equal "true\n", stdout
  end

  def test_encoded_strings_and_frozen_literal_identity
    assert_program(<<~'RUBY', "true\n[97, 0, 255]\nASCII-8BIT\nASCII-8BIT\n")
      # encoding: ASCII-8BIT
      # frozen_string_literal: true
      def literal; "a\x00\xff"; end
      first = literal
      5.times { GC.start }
      p first.equal?(literal) && literal.equal?("a\x00\xff")
      p literal.bytes
      puts literal.encoding.name
      puts "ascii".encoding.name
    RUBY
    assert_program(<<~'RUBY', "[233]\nISO-8859-1\n")
      # encoding: ISO-8859-1
      value = "\xe9"
      p value.bytes
      puts value.encoding.name
    RUBY
  end

  def test_constant_lookup_errors_preserve_class_and_module_locations
    code = <<~RUBY
      module LocationModule
        class LocationClass
          MissingLocationConstant
        end
      end
    RUBY
    _, stderr, status = run_cli('-e', code)
    assert_equal 1, status.exitstatus
    assert_includes stderr, "-e:3:in '<class:LocationClass>'"
    assert_includes stderr, "-e:2:in '<module:LocationModule>'"
    assert_includes stderr, "-e:1:in '<main>'"
  end

  def test_runtime_exception_unwinds_through_llvm_frame
    stdout, stderr, status = run_cli('-e', 'puts "before"; raise "llvm exception"; puts "after"')
    assert_equal 1, status.exitstatus
    assert_equal "before\n", stdout
    assert_includes stderr, 'llvm exception (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_ir_and_object_emission_need_no_cpp_compiler
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      env = { 'CXX' => File.join(dir, 'no-cpp-compiler') }
      stdout, stderr, status = run_cli('--emit-llvm', '-e', 'puts 40 + 2', env: env)
      assert status.success?, stderr
      assert_includes stdout, 'define i64 @nat_llvm_eval'
      refute_includes stdout, '#include'
      path = File.join(dir, 'program.o')
      ir_path = File.join(dir, 'program.ll')
      File.write(ir_path, stdout)
      emit = <<~RUBY
        require #{File.join(ROOT, 'lib/natalie').inspect}
        require #{File.join(ROOT, 'lib/natalie/compiler/backends/llvm_backend/native').inspect}
        Natalie::Compiler::LlvmBackend::Native.new.emit_object(File.read(#{ir_path.inspect}), #{path.inspect})
      RUBY
      _, stderr, status = Open3.capture3(env, RbConfig.ruby, '-e', emit)
      assert status.success?, stderr
      assert_operator File.size(path), :>, 0
    end
  end

  def test_cpp_driver_only_links_precompiled_objects
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      driver = File.join(dir, 'link-only')
      File.write(driver, <<~SH)
        #!/bin/sh
        for arg do
          case "$arg" in
            -c|-x|*.cpp|*.cc) echo 'unexpected C++ compilation' >&2; exit 99 ;;
          esac
        done
        exec "$NAT_LLVM_REAL_CXX" "$@"
      SH
      File.chmod(0o755, driver)
      env = { 'CXX' => driver, 'NAT_LLVM_REAL_CXX' => ENV.fetch('CXX', 'c++') }
      stdout, stderr, status = run_cli('-e', 'puts 42', env: env)
      assert status.success?, stderr
      assert_equal "42\n", stdout
      assert Natalie::Compiler::LlvmBackend::RUNTIME_OBJECTS.all? { |path| File.file?(path) }
    end
  end

  def test_keep_source_retains_usable_llvm_ir
    stdout, stderr, status = run_cli('--keep-source', '-e', 'puts 42')
    assert status.success?, stderr
    assert_includes stdout, "42\n"
    path = stdout[/source file path is: (.+\.ll)/, 1]
    refute_nil path, stdout
    assert_includes File.read(path), '@nat_llvm_eval('
    Dir.mktmpdir('natalie-retained-ir') do |dir|
      require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
      object = File.join(dir, 'retained.o')
      Natalie::Compiler::LlvmBackend::Native.new.emit_object(File.read(path), object)
      assert File.size?(object)
    end
  ensure
    File.unlink(path) if path && File.file?(path)
  end

  def test_print_objects_keeps_allocations_and_dumps_them_at_exit
    stdout, stderr, status = run_cli('--print-objects', '-e', 'puts "llvm object dump"')
    assert status.success?, stderr
    assert_includes stdout, "llvm object dump\n"
    assert_match(/<StringObject 0x[0-9a-f]+ string="llvm object dump">/, stdout + stderr)
    assert_match(/Total allocations: \d+/, stdout + stderr)
  end

  def test_profile_app_records_runtime_events
    Dir.mktmpdir('natalie-llvm-profile') do |dir|
      stdout, stderr, status = run_cli('--profile-app', '-e', 'puts "llvm profile"; GC.start', chdir: dir)
      assert status.success?, stderr
      assert_includes stdout, "llvm profile\n"
      path = stdout[/Profile path: (.+)/, 1]
      refute_nil path, stdout
      require 'json'
      events = JSON.parse(File.read(path))
      assert events.any? { |event| event['name'].include?('puts') }, events.inspect
      assert events.any? { |event| event['name'] == 'GC_Collect' }, events.inspect
    end
  end

  def compile_shared_library(dir, name, code)
    path = File.join(dir, 'build', "#{name}.#{RbConfig::CONFIG.fetch('SOEXT')}")
    FileUtils.mkdir_p(File.dirname(path))
    _, stderr, status = run_cli('--compilation-type=shared-object', '-c', path, '-e', code)
    assert status.success?, stderr
    symbols, stderr, status = Open3.capture3('nm', '-g', path)
    assert status.success?, stderr
    initializer = Natalie::Compiler::NativeBuild.object_name(path)
    symbol = symbols.lines.map { |line| line.split.last }.find { |name| name&.include?("init_#{initializer}") }
    refute_nil symbol, symbols
    symbol = symbol.delete_prefix('_') if RUBY_PLATFORM.include?('darwin')
    [path, symbol]
  end

  def shared_library_loader
    <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/shared_library.cpp').inspect}
      __ld_flags__ '-ldl'
      class SharedLibraryLoader
        __bind_static_method__ :load, :LlvmSharedLibrary_load, 3
      end
    RUBY
  end

  def test_shared_libraries_load_without_symbol_collisions
    Dir.mktmpdir('natalie-shared-test') do |dir|
      first = compile_shared_library(File.join(dir, 'first'), 'library-with-dashes', <<~RUBY)
        require 'natalie/inline'
        __define_method__ :native_answer, [], 'return Value::integer(1);'
        def across(peer)
          peer.receive { return :first }
          :wrong
        end
        def answer
          GC.start
          ['first', native_answer]
        end
      RUBY
      second = compile_shared_library(File.join(dir, 'second'), 'library-with-dashes', <<~RUBY)
        require 'natalie/inline'
        __define_method__ :native_answer, [], 'return Value::integer(9);'
        require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
        __bind_method__ :subtract, :LlvmFixture_subtract, 2
        __bind_static_method__ :apply, :LlvmFixture_yield, 1
        def receive
          yield
          :wrong
        end
        def answer
          GC.start
          ['second', native_answer, subtract(20, 3), self.class.apply(6) { |n| n * 7 }]
        end
      RUBY
      code = shared_library_loader + <<~RUBY
        first = Class.new
        second = Class.new
        original_name = $0
        p SharedLibraryLoader.load(#{first[0].inspect}, #{first[1].inspect}, first)
        p SharedLibraryLoader.load(#{second[0].inspect}, #{second[1].inspect}, second)
        p [first.new.answer, second.new.answer, first.new.answer]
        p $llvm_extension_initialized
        p $0 == original_name
        p first.new.across(second.new)
      RUBY
      stdout, stderr, status = run_cli('-e', code)
      assert status.success?, stderr
      assert_equal ":answer\n:answer\n[[\"first\", 1], [\"second\", 9, 17, 42], [\"first\", 1]]\n1\ntrue\n:first\n",
                   stdout
      assert_empty stderr
    end
  end

  def test_shared_library_returns_and_exceptions_cross_the_cpp_abi
    Dir.mktmpdir('natalie-shared-test') do |dir|
      plain = compile_shared_library(dir, 'plain', '6 * 7')
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, <<~RUBY)
        begin
          $shared_dependency = 7
          return
        ensure
          $shared_dependency += 1
        end
      RUBY
      returning = compile_shared_library(dir, 'returning', <<~RUBY)
        require #{dependency.inspect}
        begin
          return 42
        ensure
          $shared_ensure = true
        end
      RUBY
      raising = compile_shared_library(dir, 'raising', <<~RUBY)
        begin
          raise 'shared failure'
        ensure
          $shared_ensure = :exception
        end
      RUBY
      code = shared_library_loader + <<~RUBY
        p SharedLibraryLoader.load(#{plain[0].inspect}, #{plain[1].inspect}, Module.new)
        p SharedLibraryLoader.load(#{returning[0].inspect}, #{returning[1].inspect}, Module.new)
        p $shared_ensure
        p $shared_dependency
        begin
          SharedLibraryLoader.load(#{raising[0].inspect}, #{raising[1].inspect}, Module.new)
        rescue => e
          p [e.message, $shared_ensure]
        end
      RUBY
      stdout, stderr, status = run_cli('-e', code)
      assert status.success?, stderr
      assert_equal "42\n42\ntrue\n8\n[\"shared failure\", :exception]\n", stdout
      assert_empty stderr
    end
  end

  def test_short_circuit_branches_merge_the_entire_stack
    assert_program(
      'x = nil; p [x || 3, false && 4, 5 && 6]; p(10 + (x || 2)); p(true || false)',
      "[3, false, 6]\n12\ntrue\n",
    )
  end

  def test_real_spec_runner_reports_assertion_failures
    Dir.mktmpdir('natalie-llvm-spec') do |dir|
      file = File.join(dir, 'failure_spec.rb')
      File.write(file, <<~RUBY)
        require #{File.join(ROOT, 'spec/spec_helper').inspect}
        describe 'LLVM runner' do
          it('reports a failed assertion') { nil.should == true }
        end
      RUBY
      stdout, stderr, status = run_cli(file)
      assert_equal 1, status.exitstatus, stderr
      assert_includes stdout, '1 spec(s) failed.'
      assert_includes stdout, '0 spec(s) errored.'
      assert_empty stderr
    end
  end

  def native_extension_program
    <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class NativeFixture
        __bind_method__ :subtract, :LlvmFixture_subtract, 2
        __bind_static_method__ :apply, :LlvmFixture_yield, 1
      end
      p $llvm_extension_initialized
      p NativeFixture.new.subtract(20, 3)
      p NativeFixture.apply(6) { |n| n * 7 }
      __function__ 'llvm_fixture_scale', ['double', 'int'], 'double'
      p __call__('llvm_fixture_scale', 2.5, 3)
    RUBY
  end

  def test_inline_cpp_method_definition
    assert_program(
      'require "natalie/inline"; class NativeAnswer; __define_method__(:answer, [:n], "return n.send(env, \"+\"_s, { Value::integer(1) });"); end; puts NativeAnswer.new.answer(41)',
      "42\n",
    )
  end

  def test_native_extension_allocation_constants_and_compile_flags
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      __cxx_flags__ '-DLLVM_NATIVE_TEST_CONSTANT=23'
      class NativeAllocation
        __alloc_func__ :LlvmFixture_allocate
        __constant__ 'ANSWER', 'int', 'LLVM_NATIVE_TEST_CONSTANT'

        def initialize
          @initialized = $llvm_allocated
        end

        attr_reader :initialized
      end
      p NativeAllocation.new.initialized
      $llvm_allocated = false
      allocated = NativeAllocation.allocate
      p [allocated.class, allocated.initialized, $llvm_allocated]
      p NativeAllocation::ANSWER

      class DispatchProbe
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
      end
      [Proc, Enumerator::ArithmeticSequence, Symbol, Class.new.singleton_class].each do |klass|
        error = DispatchProbe.checked_exception(klass, :allocate)
        p [error.class, error.message]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      true
      [NativeAllocation, nil, true]
      23
      [TypeError, "allocator undefined for Proc"]
      [TypeError, "allocator undefined for Enumerator::ArithmeticSequence"]
      [TypeError, "allocator undefined for Symbol"]
      [TypeError, "can't create instance of singleton class"]
    OUTPUT
  end

  def test_native_exception_unwinds_through_llvm
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class NativeFailure
        __bind_static_method__ :fail, :LlvmFixture_fail
      end
      NativeFailure.fail
    RUBY
    _, stderr, status = run_cli('-e', code)
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'native extension failure (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_native_cpp_exception_from_ensure_crosses_rust_regions
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class NativeRegion
        __bind_static_method__ :throw_cpp, :LlvmFixture_throw_cpp
        __bind_static_method__ :catch_cpp, :LlvmFixture_catch_cpp
      end
      def invoke_native_block
        yield
      end
      result = NativeRegion.catch_cpp do
        begin
          raise 'enter rescue'
        rescue RuntimeError
          begin
            raise 'enter ensure'
          ensure
            invoke_native_block { NativeRegion.throw_cpp }
          end
        end
      end
      p result
    RUBY
    assert_program(code, "\"native failure after cleanup\"\n")
  end

  def test_native_cpp_exception_runs_ensure_and_can_be_replaced
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class NativeRegion
        __bind_static_method__ :throw_cpp, :LlvmFixture_throw_cpp
        __bind_static_method__ :catch_cpp, :LlvmFixture_catch_cpp
      end

      prior = RuntimeError.new('already rescued')
      log = []
      begin
        raise prior
      rescue RuntimeError
        result = NativeRegion.catch_cpp do
          begin
            begin
              NativeRegion.throw_cpp('original native error')
            rescue RuntimeError
              log << :unexpected_rescue
            ensure
              GC.start
              log << [:inner, $!.equal?(prior)]
            end
          ensure
            log << [:outer, $!.equal?(prior)]
          end
        end
        p [result, log, $!.equal?(prior)]
      end

      p NativeRegion.catch_cpp {
        begin
          NativeRegion.throw_cpp('discarded native error')
        ensure
          NativeRegion.throw_cpp('replacement native error')
        end
      }

      replacement = RuntimeError.new('replacement Ruby error')
      begin
        begin
          NativeRegion.throw_cpp('discarded native error')
        ensure
          raise replacement
        end
      rescue RuntimeError => error
        p error.equal?(replacement)
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      ["original native error", [[:inner, true], [:outer, true]], true]
      "replacement native error"
      true
    OUTPUT
  end

  def test_checked_dispatch_returns_exceptions_from_methods_and_method_missing
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
        def fail_checked
          raise $checked_error
        end
        def method_missing(name, *)
          raise $checked_error if name == :unknown_checked
          super
        end
      end
      class Integer
        def fail_checked
          raise $checked_error
        end
      end

      $checked_error = RuntimeError.new('checked method failure')
      receiver = DispatchProbe.new
      p [
        DispatchProbe.checked_exception(receiver, :fail_checked).equal?($checked_error),
        DispatchProbe.checked_exception(receiver, :unknown_checked).equal?($checked_error),
        DispatchProbe.checked_exception(1, :fail_checked).equal?($checked_error),
      ]

      begin
        raise $checked_error
      rescue RuntimeError
        p [
          DispatchProbe.checked_exception(Kernel, :raise).equal?($checked_error),
          DispatchProbe.checked_exception(receiver, :fail, true).equal?($checked_error),
        ]
      end
    RUBY
    assert_program(code, "[true, true, true]\n[true, true]\n")
  end

  def test_native_extension_in_required_ruby_file
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'library.rb')
      File.write(file, native_extension_program)
      assert_program("require #{file.inspect}; p NativeFixture.new.subtract(10, 4)", "1\n17\n42\n7.5\n6\n")
    end
  end

  def test_checked_argument_lookup_rejects_overflow_into_a_caller_frame
    assert_program(<<~RUBY, "[:nested, false, nil]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class ArgumentLookup
        __bind_static_method__ :check, :LlvmFixture_argument_lookup, 1
      end
      def call_lookup(caller_argument)
        ArgumentLookup.check(:nested)
      end
      p call_lookup(:outer)
    RUBY
  end

  def test_native_extension_ir_emission_needs_no_cpp_compiler
    stdout, stderr, status =
      run_cli('--emit-llvm', '-e', native_extension_program, env: { 'CXX' => '/no-cpp-compiler' })
    assert status.success?, stderr
    assert_includes stdout, 'call void @nat_llvm_init_extensions'
    assert_includes stdout, 'declare i64 @nat_llvm_ext_'
    refute_includes stdout, '#include'
  end

  def test_builtin_tempfile_cpp_extension
    assert_program(
      'require "natalie/inline"; require "tempfile.cpp"; class NativeTempfile; __bind_method__ :initialize, :Tempfile_initialize; def file; @tmpfile; end; end; file = NativeTempfile.new("llvm", "/tmp").file; file.write("native works"); file.rewind; p file.read; path = file.path; file.close; File.unlink(path)',
      "\"native works\"\n",
    )
  end

  def test_multiple_object_initializers_link_with_native_macros_and_shared_ruby_dependencies
    [false, true].each do |cached|
      Dir.mktmpdir('natalie-object-initializers') do |dir|
        dependency = File.join(dir, 'dependency.rb')
        File.write(dependency, '$object_dependency_loads = ($object_dependency_loads || 0) + 1')
        first = File.join(dir, 'first.rb')
        second = File.join(dir, 'second.rb')
        File.write(first, <<~RUBY)
          $object_zero = $0
          require #{dependency.inspect}
          require 'natalie/inline'
          class FirstInitializer
            __define_method__ :answer, [], 'return Value::integer(40);'
          end
          $object_reader = -> { FirstInitializer.new.answer }
        RUBY
        File.write(second, <<~RUBY)
          require #{dependency.inspect}
          require 'natalie/inline'
          class SecondInitializer
            __define_method__ :answer, [], 'return Value::integer(2);'
          end
          GC.start
          p [$object_reader.call, SecondInitializer.new.answer, $object_dependency_loads, $0 == $object_zero]
        RUBY
        objects =
          [first, second].map do |source|
            object = "#{source}.o"
            options = ['--compilation-type=object', '-c', object]
            options += ["--build-dir=#{File.join(dir, 'cache')}", '--build-quietly'] if cached
            _, stderr, status = run_cli(*options, source)
            assert status.success?, stderr
            object
          end
        executable = File.join(dir, 'program')
        link_initializer_objects(objects, executable)
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "[40, 2, 1, true]\n", stdout
        assert_empty stderr
      end
    end
  end

  def test_object_initializers_preserve_return_values_and_ensure
    Dir.mktmpdir('natalie-object-return') do |dir|
      plain = File.join(dir, 'plain.o')
      returning = File.join(dir, 'returning.o')
      [[plain, '40 + 2'], [returning, 'begin; return 43; ensure; puts :ensured; end']].each do |object, code|
        _, stderr, status = run_cli('--compilation-type=object', '-c', object, '-e', code)
        assert status.success?, stderr
      end
      executable = File.join(dir, 'program')
      link_initializer_objects([plain, returning], executable, print_results: true)
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "42\nensured\n43\n", stdout
      assert_empty stderr
    end
  end

  def test_native_extension_executable_and_combined_object
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      executable = File.join(dir, 'program')
      object = File.join(dir, 'program.o')
      _, stderr, status = run_cli('-c', executable, '-e', native_extension_program)
      assert status.success?, stderr
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "1\n17\n42\n7.5\n", stdout
      _, stderr, status = run_cli('--compilation-type=object', '-c', object, '-e', native_extension_program)
      assert status.success?, stderr
      linked = File.join(dir, 'from-object')
      link_initializer_objects([object], linked)
      stdout, stderr, status = Open3.capture3(linked)
      assert status.success?, stderr
      assert_equal "1\n17\n42\n7.5\n", stdout
    end
  end

  def test_anonymous_arguments_and_blocks_survive_closure_capture
    assert_program(
      'def capture(*); proc { GC.start; [*] }; end; p capture(1,2).call; def relay(&); [1,2].map(&); end; p relay { |x| x * 3 }',
      "[1, 2]\n[3, 6]\n",
    )
  end

  def test_binary_regexp_literals
    assert_program(<<~'RUBY', "ASCII-8BIT\ntrue\nnil\nUTF-8\n[195, 169]\n")
      # encoding: binary
      pattern = /\xAA/
      puts pattern.encoding.name
      p pattern.match?("\xAA")
      p pattern.match("\nA")
      puts /./u.encoding.name
      p /./u.match("\u{e9}")[0].bytes
    RUBY
  end

  def test_case_matching_keeps_other_expression_operands
    assert_program(
      'p [7, case 2; when 1; 10; when 2; 20; else; 30; end, 8]; a,b = [4,5]; p [a,b]',
      "[7, 20, 8]\n[4, 5]\n",
    )
  end

  def test_rescue_results_and_nested_exception_state
    assert_program(
      'p [10, (begin; raise "outer"; rescue => e; p $!.message; begin; raise "inner"; rescue; p $!.message; end; p $!.message; 20; end), 30]; p $!',
      "\"outer\"\n\"inner\"\n\"outer\"\n[10, 20, 30]\nnil\n",
    )
  end

  def test_rescue_matcher_propagates_checked_exits
    code = <<~'RUBY'
      reject = Class.new
      def reject.===(error)
        GC.start
        p [:reject, error.message]
        false
      end
      stop = Class.new
      def stop.===(error)
        GC.start
        throw :finished, error
      end
      after = Class.new
      def after.===(_)
        raise 'matcher should not run'
      end

      original = RuntimeError.new('original')
      returned = catch(:finished) do
        begin
          raise original
        rescue reject, stop, after
          raise 'handler should not run'
        ensure
          puts 'ensure'
        end
      end
      p [returned.equal?(original), $!.nil?]
    RUBY
    assert_program(code, "[:reject, \"original\"]\nensure\n[true, true]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_match_exception_checked'
  end

  def test_ensure_runs_for_returns_and_block_breaks
    assert_program(
      'def f; begin; return 2; ensure; puts :method; end; end; p f; p(1.times { begin; break 4; ensure; puts :block; end }); def g; [1].each { return 8 }; 9; end; p g',
      "method\n2\nblock\n4\n8\n",
    )
  end

  def test_ensure_regions_return_checked_send_exits_through_rust_callbacks
    code = <<~'RUBY'
      def invoke(log)
        begin
          :receiver.tap do |value|
            begin
              raise "from #{value}"
            ensure
              GC.start
              log << [:block, $!.message]
            end
          end
        ensure
          log << [:method, $!.message]
        end
      end

      log = []
      begin
        invoke(log)
      rescue RuntimeError => error
        p [error.message, log]
      end
    RUBY
    assert_program(code, "[\"from receiver\", [[:block, \"from receiver\"], [:method, \"from receiver\"]]]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_send_checked'
    assert_includes ir, 'call i32 @nat_llvm_ensure_checked'
    assert_includes ir, 'call i64 @nat_llvm_block_checked'
    assert_match(/ret i32 %/, ir)
  end

  def test_checked_blocks_consume_redo_and_next_when_called_from_rust
    assert_program(<<~RUBY, "[[:next_value, 2], [1, 1, 2]]\n:returned\n")
      visits = []
      result = [1, 2].map do |value|
        begin
          redo if visits.empty?
          next :next_value if value == 1
          value
        ensure
          visits << value
        end
      end
      p [result, visits]

      def call_rust
        :receiver.tap { return :returned }
        :unreachable
      end
      p call_rust
    RUBY
  end

  def test_checked_methods_preserve_returns_from_aliased_block_methods
    code = <<~RUBY
      def install(klass)
        klass.define_method(:converted) do |value|
          return value if value == :early
          :normal
        end
        klass.alias_method(:renamed, :converted)
      end

      klass = Class.new
      install(klass)
      receiver = klass.new
      p [receiver.converted(:early), receiver.renamed(:early), receiver.renamed(:other)]
    RUBY
    assert_program(code, "[:early, :early, :normal]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call void @nat_llvm_define_method_checked'
    assert_match(/define internal i32 @fn\w*\(ptr %env, i64 %self, ptr %args, ptr %block, ptr %outcome\)/, ir)
  end

  def test_checked_calls_preserve_exits_through_forwarding_super_and_splatted_yield
    code = <<~RUBY
      class CheckedParent
        def run(values, splatted)
          if splatted
            yield(*values)
          else
            yield values.first
          end
        ensure
          puts :yield_cleanup
        end
      end

      class CheckedChild < CheckedParent
        def run(...)
          super
        ensure
          puts :super_cleanup
        end
      end

      def forward(...)
        CheckedChild.new.run(...)
      ensure
        puts :forward_cleanup
      end

      p catch(:done) { forward([:pending], true) { |value| throw :done, value } }
      p forward([:normal], false) { |value| value }
    RUBY
    assert_program(
      code,
      "yield_cleanup\nsuper_cleanup\nforward_cleanup\n:pending\nyield_cleanup\nsuper_cleanup\nforward_cleanup\n:normal\n",
    )
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    %w[send_dynamic super yield_array yield].each do |operation|
      assert_includes ir, "call i32 @nat_llvm_#{operation}_checked"
    end
  end

  def test_throw_runs_nested_ensures_and_preserves_the_pending_value_and_exception_state
    assert_program(<<~'RUBY', "[\"payload\", [[:inner, \"outer\"], [:outer, \"outer\"]]]\nnil\n")
      events = []
      result = catch(:done) do
        begin
          raise 'outer'
        rescue
          begin
            begin
              throw :done, String.new('payload')
            rescue Exception
              events << :rescued
            ensure
              GC.start
              events << [:inner, $!.message]
            end
          ensure
            events << [:outer, $!.message]
          end
        end
      end
      p [result, events]
      p $!
    RUBY
  end

  def test_native_catch_and_throw_return_checked_exits
    assert_program(<<~RUBY, "[true, true, [:throw, :catch]]\n[UncaughtThrowError, :missing, true]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      payload = Object.new
      returned = []
      direct = Kernel.catch(:target) do
        value = DispatchProbe.checked_throw(Kernel, :throw, :target, payload)
        returned << :throw
        value
      end
      nested = Kernel.catch(:target) do
        value = DispatchProbe.checked_throw(Kernel, :catch, :inner) { Kernel.throw(:target, payload) }
        returned << :catch
        value
      end
      p [direct.equal?(payload), nested.equal?(payload), returned]

      uncaught = DispatchProbe.checked_throw(Kernel, :throw, :missing, payload)
      p [uncaught.class, uncaught.tag, uncaught.value.equal?(payload)]
    RUBY
  end

  def test_object_construction_returns_checked_initializer_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        __bind_static_method__ :catch_cpp, :LlvmFixture_catch_cpp
      end

      $construction_events = []
      class Constructed
        attr_reader :value

        def initialize(value:, error: nil)
          @value = yield value if block_given?
          raise error if error
          false
        ensure
          $construction_events << value
        end
      end

      instance = Constructed.new(value: :ok) { |value| [value] }
      p [instance.class, instance.value]
      p catch(:construction) {
        result = DispatchProbe.checked_throw(Constructed, :new, value: :throw) do |value|
          GC.start
          throw :construction, value
        end
        [:checked, result]
      }
      error = RuntimeError.new('initializer failed')
      p DispatchProbe.checked_throw(Constructed, :new, value: :raise, error: error).equal?(error)
      class NativeInitializer
        __bind_method__ :initialize, :LlvmFixture_throw_cpp
      end
      puts DispatchProbe.catch_cpp { NativeInitializer.new }
      p $construction_events
    RUBY
    assert_program(code, <<~OUTPUT)
      [Constructed, [:ok]]
      [:checked, :throw]
      true
      native failure after cleanup
      [:ok, :throw, :raise]
    OUTPUT
  end

  def test_method_lookup_reports_the_matching_owner_after_cache_warmup
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :lookup_owner, :LlvmFixture_lookup_method_owner, 2
      end

      mod = Module.new do
        def target
          :body
        end
      end
      klass = Class.new { include mod }
      p DispatchProbe.lookup_owner(klass, :target).equal?(mod)
      klass.send(:private, :target)
      p DispatchProbe.lookup_owner(klass, :target).equal?(klass)
      klass.send(:undef_method, :target)
      p DispatchProbe.lookup_owner(klass, :target)
    RUBY
    assert_program(code, "true\ntrue\nnil\n")
  end

  def test_missing_dispatch_returns_checked_exits_from_probes_and_handlers
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
      end

      receiver = Object.new
      def receiver.method_missing(name, value:)
        yield [name, value]
      end
      p catch(:target) {
        value = DispatchProbe.checked_throw(receiver, :virtual, value: :keyword) do |pair|
          GC.start
          throw :target, pair
        end
        [:checked, value]
      }
      error = DispatchProbe.checked_exception(Object.new, :unavailable)
      p [error.class, error.name, error.args]

      class NoMissingHandler < BasicObject
        undef_method :method_missing
      end
      fallback = NoMissingHandler.new
      error = DispatchProbe.checked_throw(fallback, :absent, :first, :second)
      p [error.name, error.args, error.receiver.equal?(fallback)]

      class NoMethodError
        DIAGNOSTIC_ERROR = RuntimeError.new('interrupted diagnostic')
        alias original_initialize initialize

        def initialize(*arguments, **keywords)
          case arguments[1]
          when :throw_from_diagnostic
            GC.start
            throw :target, keywords[:receiver]
          when :raise_from_diagnostic
            raise DIAGNOSTIC_ERROR
          end
          original_initialize(*arguments, **keywords)
        end
      end
      target = Object.new
      p catch(:target) {
        [:checked, DispatchProbe.checked_throw(target, :throw_from_diagnostic).equal?(target)]
      }
      p DispatchProbe.checked_exception(fallback, :raise_from_diagnostic).equal?(NoMethodError::DIAGNOSTIC_ERROR)

      class MissingReceiver < BasicObject
        undef_method :method_missing
        def respond_to_missing?(name, *)
          ::Kernel.throw :target, [:heap_probe, name]
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(MissingReceiver.new, :virtual)] }

      class Integer
        def respond_to?(name, include_all = false)
          throw :target, [:immediate_probe, name, include_all] if name == :method_missing
          super
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(1, :virtual)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, [:virtual, :keyword]]
      [NoMethodError, :unavailable, []]
      [:absent, [:first, :second], true]
      [:checked, true]
      true
      [:checked, [:heap_probe, :method_missing]]
      [:checked, [:immediate_probe, :method_missing, true]]
    OUTPUT
  end

  def test_respond_to_hooks_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      receiver = Object.new
      def receiver.respond_to_missing?(name, include_all)
        GC.start
        throw :target, [name, include_all]
      end
      class << receiver
        private
        def hidden
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(receiver, :respond_to?, :hidden, false)] }
      p catch(:target) { [:checked, DispatchProbe.checked_throw(receiver, :respond_to?, :missing, true)] }
      p receiver.respond_to?(:hidden, true)

      leaf = Object.new
      def leaf.respond_to?(name, include_all)
        throw :target, [name, include_all]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw([leaf], :dig, 0, :nested)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, [:hidden, false]]
      [:checked, [:missing, true]]
      true
      [:checked, [:dig, true]]
    OUTPUT
  end

  def test_dynamic_invocation_returns_checked_exits_with_keywords_and_blocks
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end
      class DynamicTarget
        def action(value:)
          GC.start
          yield value
        end
        def respond_to_missing?(name, *)
          name == :virtual || super
        end
        def method_missing(name, *args, **keywords, &block)
          return action(**keywords, &block) if name == :virtual
          super
        end
      end

      receiver = DynamicTarget.new
      cases = [
        [receiver, :send, :action],
        [receiver, :__send__, :action],
        [receiver, :public_send, :action],
        [receiver.method(:action), :call],
        [receiver.method(:virtual), :[]],
        [receiver.method(:action).to_proc, :call],
        [receiver.method(:virtual).to_proc, :call],
        [DynamicTarget.instance_method(:action), :bind_call, receiver],
      ]
      p cases.map { |target, name, *arguments|
        catch(:target) do
          value = DispatchProbe.checked_throw(target, name, *arguments, value: :payload) do |received|
            throw :target, received
          end
          [:checked, value]
        end
      }
    RUBY
    assert_program(code, "[#{Array.new(8, '[:checked, :payload]').join(', ')}]\n")
  end

  def test_native_proc_and_hash_defaults_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      callback = -> (key) do
        GC.start
        throw :target, key
      end
      p [:call, :[], :===, :yield].map { |name|
        catch(:target) { [:checked, DispatchProbe.checked_throw(callback, name, name)] }
      }

      defaults = Hash.new { |hash, key| callback.call([hash.size, key]) }
      p [:[], :default].map { |name|
        catch(:target) { [:checked, DispatchProbe.checked_throw(defaults, name, name)] }
      }

      overridden = {}
      def overridden.default(key)
        throw :target, [:override, key]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(overridden, :[], :missing)] }

      local_break = -> { break :local }
      p local_break.call
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :call], [:checked, :[]], [:checked, :===], [:checked, :yield]]
      [[:checked, [0, :[]]], [:checked, [0, :default]]]
      [:checked, [:override, :missing]]
      :local
    OUTPUT
  end

  def test_native_dig_propagates_checked_lookup_and_nested_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      leaf = Object.new
      def leaf.dig(key)
        GC.start
        throw :target, key
      end
      defaulted = Hash.new { |_, key| throw :target, key }
      index = Object.new
      def index.to_int
        throw :target, :coercion
      end
      cases = [
        [[leaf], 0, :array_leaf],
        [{ leaf: leaf }, :leaf, :hash_leaf],
        [defaulted, :default],
        [[1], index],
      ]
      cases.each do |arguments|
        p catch(:target) { [:checked, DispatchProbe.checked_throw(arguments.shift, :dig, *arguments)] }
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, :array_leaf]
      [:checked, :hash_leaf]
      [:checked, :default]
      [:checked, :coercion]
    OUTPUT
  end

  def test_native_fetch_bindings_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [[[:first], 0, 9], [{ found: :first }, :found, :missing]].each do |receiver, present, missing|
        single = catch(:target) do
          result = DispatchProbe.checked_throw(receiver, :fetch, missing) do |key|
            GC.start
            throw :target, key
          end
          [:checked, result]
        end
        multiple = catch(:target) do
          result = DispatchProbe.checked_throw(receiver, :fetch_values, present, missing) do |key|
            GC.start
            throw :target, key
          end
          [:checked, result]
        end
        p [single, multiple]
      end

      index = Object.new
      def index.to_int
        throw :target, :conversion
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw([:first], :fetch, index)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, 9], [:checked, 9]]
      [[:checked, :missing], [:checked, :missing]]
      [:checked, :conversion]
    OUTPUT
  end

  def test_hash_splat_propagates_a_checked_conversion_exit
    code = <<~'RUBY'
      payload = Object.new
      source = Object.new
      source.define_singleton_method(:to_hash) { throw :target, payload }
      result = catch(:target) do
        begin
          { first: 1, **source }
        ensure
          GC.start
          puts :cleanup
        end
      end
      p result.equal?(payload)
    RUBY
    assert_program(code, "cleanup\ntrue\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_hash_merge_checked'
  end

  def test_native_hash_transformations_return_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      hash = { first: 1, stop: 2 }
      pair = Object.new
      def pair.to_ary
        GC.start
        throw :target, :coercion
      end
      result = catch(:target) do
        [:checked, DispatchProbe.checked_throw(hash, :to_h) { |key, value| key == :stop ? pair : [key, value] }]
      end
      hash[:inserted] = 3
      p [result, hash.to_a]

      [:merge, :merge!, :update].each do |method|
        receiver = { first: 1, stop: 2 }
        source = { first: 10, stop: 20, unread: 30 }
        result = catch(:target) do
          value = DispatchProbe.checked_throw(receiver, method, source) do |key, old, incoming|
            GC.start
            throw :target, :conflict if key == :stop
            old + incoming
          end
          [:checked, value]
        end
        source[:inserted] = 40
        p [method, result, receiver.to_a, source.keys]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :coercion], [[:first, 1], [:stop, 2], [:inserted, 3]]]
      [:merge, [:checked, :conflict], [[:first, 1], [:stop, 2]], [:first, :stop, :unread, :inserted]]
      [:merge!, [:checked, :conflict], [[:first, 11], [:stop, 2]], [:first, :stop, :unread, :inserted]]
      [:update, [:checked, :conflict], [[:first, 11], [:stop, 2]], [:first, :stop, :unread, :inserted]]
    OUTPUT
  end

  def test_native_hash_traversal_releases_its_cursor_before_returning_a_checked_throw
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:each, :each_pair, :delete_if, :keep_if].each do |method|
        hash = { dropped: 1, stop: 2, unread: 3 }
        visited = []
        result = catch(:target) do
          value = DispatchProbe.checked_throw(hash, method) do |key, value|
            visited << [key, value]
            GC.start
            throw :target, :stopped if key == :stop
            method == :delete_if
          end
          [:checked, value]
        end
        hash[:inserted] = 4
        p [result, visited, hash.keys]
      end

      hash = {}
      def hash.enum_for(name)
        throw :target, [name, block_given?]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(hash, :each_pair)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:dropped, :stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:dropped, :stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:stop, :unread, :inserted]]
      [:checked, [:each, true]]
    OUTPUT
  end

  def test_native_array_filters_compact_before_returning_a_checked_throw
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:select, :filter, :reject, :select!, :filter!, :reject!, :keep_if, :delete_if].each do |method|
        array = [0, 1, 2, 3]
        keep_truthy = ![:reject, :reject!, :delete_if].include?(method)
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            GC.start
            throw :target, :stopped if item == 2
            item == 0 ? !keep_truthy : keep_truthy
          end
          [:checked, value]
        end
        p [method, result, array]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [:select, [:checked, :stopped], [0, 1, 2, 3]]
      [:filter, [:checked, :stopped], [0, 1, 2, 3]]
      [:reject, [:checked, :stopped], [0, 1, 2, 3]]
      [:select!, [:checked, :stopped], [1, 2, 3]]
      [:filter!, [:checked, :stopped], [1, 2, 3]]
      [:reject!, [:checked, :stopped], [1, 2, 3]]
      [:keep_if, [:checked, :stopped], [1, 2, 3]]
      [:delete_if, [:checked, :stopped], [1, 2, 3]]
    OUTPUT
  end

  def test_native_array_traversal_returns_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      array = [0, 1, 2]
      def array.enum_for(name)
        throw :target, [name, block_given?]
      end

      [:each, :each_index, :reverse_each, :drop_while].each do |method|
        visited = []
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            visited << item
            throw :target, :stopped if item == 1
            true
          end
          [:checked, value]
        end
        enum = catch(:target) { [:checked, DispatchProbe.checked_throw(array, method)] }
        p [result, visited, enum]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :stopped], [0, 1], [:checked, [:each, true]]]
      [[:checked, :stopped], [0, 1], [:checked, [:each_index, true]]]
      [[:checked, :stopped], [2, 1], [:checked, [:reverse_each, true]]]
      [[:checked, :stopped], [0, 1], [:checked, [:drop_while, false]]]
    OUTPUT
  end

  def test_native_array_map_returns_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:map, :collect, :map!, :collect!].each do |method|
        array = [1, 2, 3]
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            GC.start
            throw :target, :stopped if item == 2
            item * 10
          end
          [:checked, value]
        end
        p [method, result, array]
      end

      array = []
      def array.enum_for(*)
        throw :target, :map_enumerator
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(array, :map)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:map, [:checked, :stopped], [1, 2, 3]]
      [:collect, [:checked, :stopped], [1, 2, 3]]
      [:map!, [:checked, :stopped], [10, 2, 3]]
      [:collect!, [:checked, :stopped], [10, 2, 3]]
      [:checked, :map_enumerator]
    OUTPUT
  end

  def test_native_tap_and_loop_return_checked_block_exits
    assert_program(<<~RUBY, "[[:checked, :tap], [:checked, :loop], [:checked, :result], [:checked, :enum_for]]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      receiver = Object.new
      def receiver.enum_for(*)
        throw :target, :enum_for
      end
      stop = Class.new(StopIteration) do
        def result
          throw :target, :result
        end
      end
      probe = -> (method, &block) do
        catch(:target) do
          [:checked, DispatchProbe.checked_throw(receiver, method, &block)]
        end
      end
      p [
        probe.call(:tap) { throw :target, :tap },
        probe.call(:loop) { throw :target, :loop },
        probe.call(:loop) { raise stop },
        probe.call(:loop),
      ]
    RUBY
  end

  def test_throw_from_ensure_replaces_the_pending_throw
    assert_program(<<~'RUBY', ":replacement\n")
      p catch(:done) {
        begin
          throw :done, :original
        ensure
          throw :done, :replacement
        end
      }
    RUBY
  end

  def test_lambda_return_and_block_next_run_ensure
    assert_program(
      'f = -> { begin; return 9; ensure; p :lambda; end }; p f.call; p [1,2].map { |x| begin; next x+10; ensure; p x; end }',
      ":lambda\n9\n1\n2\n[11, 12]\n",
    )
  end

  def test_return_from_rescue_and_exception_from_ensure
    assert_program(
      'def f; begin; raise "bad"; rescue; return 7; end; end; p f; begin; begin; raise "first"; ensure; raise "second"; end; rescue => e; p e.message; end; p $!',
      "7\n\"second\"\nnil\n",
    )
  end

  def test_exception_regions_share_locals_and_gc_roots
    assert_program(
      'x = "persistent"; begin; x = [x * 10]; raise "bad"; rescue; GC.start; p x[0].size; x = 4; ensure; p x; end; p x',
      "100\n4\n4\n",
    )
  end

  def test_keyword_validation_uses_runtime_diagnostics
    assert_program(
      'def f(a:,b:); end; begin; f; rescue => e; p e.message; end; def g(x,a:); end; begin; g; rescue => e; p e.message; end; def h(a:1); end; begin; h(z:2,y:3); rescue => e; p e.message; end; def none(**nil); :ok; end; p none; begin; none(x:1); rescue => e; p e.message; end',
      "\"missing keywords: :a, :b\"\n\"wrong number of arguments (given 0, expected 1; required keyword: a)\"\n\"unknown keywords: :z, :y\"\n:ok\n\"no keywords accepted\"\n",
    )
  end

  def test_keyword_ir_needs_no_generated_cpp
    code = 'def f(a:, b: 2, **rest); [a,b,rest]; end; p f(a:1,x:3)'
    stdout, stderr, status = run_cli('--emit-llvm', '-e', code, env: { 'CXX' => '/no-cpp-compiler' })
    assert status.success?, stderr
    assert_includes stdout, 'nat_llvm_check_keywords'
    refute_includes stdout, 'nat_llvm_init_extensions'
  end

  def test_tempfile_ruby_library_with_native_extension
    assert_program(
      'require "tempfile"; Tempfile.create(["llvm", ".tmp"]) { |f| f.write("real stdlib"); f.rewind; p f.read }',
      "\"real stdlib\"\n",
    )
  end

  def test_loop_jumps_run_ensure_and_return_break_value
    assert_program(
      'i=0; p(while i<5; begin; i+=1; next if i==2; break i if i==4; ensure; p i; end; end)',
      "1\n2\n3\n4\n4\n",
    )
  end

  def test_checked_nested_loops_propagate_throw_through_ensure
    code = <<~'RUBY'
      def run
        while true
          begin
            while true
              begin
                throw :done, :payload
              ensure
                puts :inner
              end
            end
          ensure
            puts :outer
          end
        end
      end

      p catch(:done) { run }
    RUBY
    assert_program(code, "inner\nouter\n:payload\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_loop_step_checked'
  end

  def test_redo_skips_loop_condition_and_runs_block_ensure
    assert_program(
      'i=0; j=0; while (i+=1)<3; j+=1; redo if j<3; end; p [i,j]; values=[]; [1].each { |x| begin; values << x; redo if values.count(x)<2; ensure; values << :ensure; end }; p values',
      "[3, 4]\n[1, :ensure, 1, :ensure]\n",
    )
  end

  def test_retry_restarts_rescue_body_and_restores_exception
    assert_program(
      'n=0; begin; n+=1; raise "again" if n<3; rescue; retry; ensure; puts :ensure; end; p n; p $!',
      "ensure\n3\nnil\n",
    )
  end

  def test_checked_retry_crosses_ensure_and_restarts_only_its_rescue
    code = <<~'RUBY'
      events = []
      attempts = 0
      begin
        attempts += 1
        raise "attempt #{attempts}" if attempts < 3
        events << [:body, $!]
      rescue RuntimeError
        begin
          retry
        ensure
          events << [:retry_cleanup, $!.message]
        end
      ensure
        events << [:final_cleanup, $!]
      end
      p events
    RUBY
    assert_program(
      code,
      "[[:retry_cleanup, \"attempt 1\"], [:retry_cleanup, \"attempt 2\"], [:body, nil], [:final_cleanup, nil]]\n",
    )
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_rescue_checked'
    assert_includes ir, 'call i32 @nat_llvm_jump_checked'
    refute_includes ir, 'call i64 @nat_llvm_try'
  end

  def test_top_level_return_crosses_loop_and_ensure_regions
    assert_program('i=0; begin; while true; i+=1; return if i==2; end; ensure; p i; end; puts :unreachable', "2\n")
    code = 'begin; [1].each { return }; ensure; puts :done; end; puts :unreachable'
    assert_program(code, "done\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'define internal i32 @nat_llvm_eval_body'
    assert_includes ir, 'call i64 @nat_llvm_run_entry'
  end

  def test_return_in_required_file_only_exits_that_file
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'early_return.rb')
      File.write(file, 'begin; puts :before; return; ensure; puts :ensured; end; puts :unreachable')
      assert_program("p require(#{file.inspect}); puts :loaded", "before\nensured\ntrue\nloaded\n")
    end
  end

  def test_failed_require_can_retry_after_checked_throw_and_exception
    Dir.mktmpdir('natalie-llvm-require') do |dir|
      file = File.join(dir, 'retry.rb')
      File.write(file, <<~'RUBY')
        $require_attempts = ($require_attempts || 0) + 1
        begin
          throw :failed, :thrown if $require_attempts == 1
          raise $require_error if $require_attempts == 2
          return
        ensure
          puts :cleanup
        end
      RUBY
      assert_program(<<~RUBY, "cleanup\n:thrown\nfalse\ncleanup\ntrue\nfalse\ncleanup\ntrue\nfalse\ntrue\n")
        $require_error = RuntimeError.new('require failed')
        p catch(:failed) { require #{file.inspect} }
        p $LOADED_FEATURES.include?(#{file.inspect})
        begin
          require #{file.inspect}
        rescue RuntimeError => error
          p error.equal?($require_error)
        end
        p $LOADED_FEATURES.include?(#{file.inspect})
        p require(#{file.inspect})
        p require(#{file.inspect})
        p $LOADED_FEATURES.include?(#{file.inspect})
      RUBY
    end
  end

  def test_defined_probes_preserve_nil_valued_variables_and_do_not_call_methods
    assert_program(
      '$g=nil; @i=nil; p [defined?($g),defined?($missing_g),defined?(@i),defined?(@missing_i),defined?(MissingConstant)]; def f; raise "not called"; end; p defined?(f); p defined?(does_not_exist); p defined?(puts); p defined?(f).frozen?',
      "[\"global-variable\", nil, \"instance-variable\", nil, nil]\n\"method\"\nnil\n\"method\"\ntrue\n",
    )
  end

  def test_instance_variable_instructions_propagate_checked_outcomes
    code = <<~'RUBY'
      class Slot
        def write(value, log)
          @value = value
        ensure
          log << [defined?(@value), @value]
        end
      end

      log = []
      slot = Slot.new
      p slot.write(:stored, log)
      p slot.write(nil, log)
      slot.freeze
      begin
        slot.write(false, log)
      rescue FrozenError => error
        p error.class
      end

      class ThrowingSlot < Slot
        def inspect
          throw :inspect, :from_inspect
        end
      end

      slot = ThrowingSlot.new.freeze
      p catch(:inspect) { slot.write(false, log) }
      p log
    RUBY
    assert_program(code, <<~OUTPUT)
      :stored
      nil
      FrozenError
      :from_inspect
      [["instance-variable", :stored], ["instance-variable", nil], ["instance-variable", nil], [nil, nil]]
    OUTPUT
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    %w[get set defined].each { |operation| assert_includes ir, "call i32 @nat_llvm_ivar_#{operation}_checked" }
  end

  def test_reflective_instance_variable_access_preserves_checked_exits_and_order
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      name = Object.new
      def name.to_str
        GC.start
        throw :coercion, :original_exit
      end

      p nil.instance_variable_defined?(name)
      p catch(:coercion) { [:checked, DispatchProbe.checked_throw(nil, :instance_variable_get, name)] }
      receiver = Object.new.freeze
      p catch(:coercion) {
        [:checked, DispatchProbe.checked_throw(receiver, :instance_variable_set, name, :value)]
      }

      receiver = Object.new
      def receiver.inspect
        throw :frozen, :inspection_exit
      end
      receiver.instance_variable_set('@stored', nil)
      p [receiver.instance_variables, receiver.instance_variable_defined?(:@stored)]
      receiver.freeze
      p catch(:frozen) {
        [:checked, DispatchProbe.checked_throw(receiver, :remove_instance_variable, :@stored)]
      }
    RUBY
    assert_program(code, <<~OUTPUT)
      false
      [:checked, :original_exit]
      [:checked, :original_exit]
      [[:@stored], true]
      [:checked, :inspection_exit]
    OUTPUT
  end

  def test_nested_and_escaping_closures_share_locals
    assert_program(
      'def counter(n); proc { |step| n = n + step; GC.start; n }; end; c = counter(10); p c.call(2); p c.call(3); x = 0; 2.times { 3.times { x = x + 1 } }; p x',
      "12\n15\n6\n",
    )
  end

  def test_wrong_method_arity_and_exception_in_callback
    stdout, stderr, status = run_cli('-e', 'def f(x); x; end; f')
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'wrong number of arguments'
    stdout, stderr, status = run_cli('-e', '1.times { raise "callback error" }')
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'callback error (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_require_load_and_separate_file_locals
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'required.rb')
      File.write(file, 'x = 99; $loads = ($loads || 0) + 1; def loaded_value; 42; end')
      assert_program(
        "x = 7; p require(#{file.inspect}); p require(#{file.inspect}); p load(#{file.inspect}); p $loads; p loaded_value; p x",
        "true\nfalse\ntrue\n2\n42\n7\n",
      )
    end
  end

  def test_const_get_keeps_its_path_and_returns_checked_callback_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      root = Module.new
      nested = Module.new
      nested.const_set(:Answer, :found)
      path = String.new('Unknown::Answer')
      root.define_singleton_method(:const_missing) do |name|
        path.replace('Replaced')
        GC.start
        nested
      end
      p [root.const_get(path), path]

      root.const_set(:Nested, nested)
      def nested.const_missing(name)
        throw :lookup, name
      end
      p catch(:lookup) {
        [:checked, DispatchProbe.checked_throw(root, :const_get, 'Nested::Missing')]
      }

      name = Object.new
      def name.to_str
        throw :lookup, :coercion
      end
      p catch(:lookup) { [:checked, DispatchProbe.checked_throw(root, :const_get, name)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:found, "Replaced"]
      [:checked, :Missing]
      [:checked, :coercion]
    OUTPUT
  end

  def test_autoload_registration_survives_gc_and_is_deferred
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'lazy.rb')
      File.write(file, '$autoload_runs = ($autoload_runs || 0) + 1; module LazySpace; Answer = 42; end')
      assert_program(<<~RUBY, "nil\ntrue\n42\n42\n1\nnil\n")
        module LazySpace; end
        def register
          LazySpace.module_eval { autoload :Answer, #{file.inspect} }
        end
        register
        5.times { GC.start }
        p $autoload_runs
        p LazySpace.autoload?(:Answer) == #{file.inspect}
        p LazySpace::Answer
        p LazySpace::Answer
        p $autoload_runs
        p LazySpace.autoload?(:Answer)
      RUBY
    end
  end

  def test_autoload_restores_a_registration_after_a_failed_provisional_value
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'retry.rb')
      File.write(file, <<~RUBY)
        $autoload_runs += 1
        module LazyRetry
          Answer = 42
        end
        raise $autoload_error if $autoload_runs == 1
      RUBY
      assert_program(<<~RUBY, "true\ntrue\n42\n2\nnil\n")
        $autoload_runs = 0
        $autoload_error = RuntimeError.new('retry this autoload')
        module LazyRetry
          autoload :Answer, #{file.inspect}
        end
        begin
          LazyRetry::Answer
        rescue RuntimeError => error
          p error.equal?($autoload_error)
        end
        GC.start
        p LazyRetry.autoload?(:Answer) == #{file.inspect}
        p LazyRetry::Answer
        p $autoload_runs
        p LazyRetry.autoload?(:Answer)
      RUBY
    end
  end

  def test_autoload_preserves_a_replacement_registration_after_a_checked_throw
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      original = File.join(dir, 'original.rb')
      replacement = File.join(dir, 'replacement.rb')
      File.write(original, <<~RUBY)
        $autoload_attempts << :original
        module LazySwitch
          autoload :Answer, #{replacement.inspect}
        end
        GC.start
        throw :autoload_exit, :original_exit
      RUBY
      File.write(replacement, '$autoload_attempts << :replacement; module LazySwitch; Answer = 42; end')
      code = <<~RUBY
        require 'natalie/inline'
        require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
        class DispatchProbe
          __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        end

        $autoload_attempts = []
        module LazySwitch
          autoload :Answer, #{original.inspect}
        end
        p catch(:autoload_exit) {
          [:checked, DispatchProbe.checked_throw(LazySwitch, :const_get, :Answer)]
        }
        p LazySwitch.autoload?(:Answer) == #{replacement.inspect}
        p LazySwitch::Answer
        p $autoload_attempts
      RUBY
      assert_program(code, <<~OUTPUT)
        [:checked, :original_exit]
        true
        42
        [:original, :replacement]
      OUTPUT
    end
  end

  def test_compiled_constant_reads_return_checked_autoload_and_missing_exits
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'exit.rb')
      File.write(file, 'throw :constant_exit, :from_autoload')
      code = <<~RUBY
        module LazyRead
          autoload :Answer, #{file.inspect}

          def self.const_missing(name)
            throw :constant_exit, name
          end
        end
        p catch(:constant_exit) {
          begin
            LazyRead::Answer
          ensure
            GC.start
            puts :cleanup
          end
        }
        p LazyRead.autoload?(:Answer) == #{file.inspect}
        p catch(:constant_exit) { LazyRead::Missing }
      RUBY
      assert_program(code, "cleanup\n:from_autoload\ntrue\n:Missing\n")
      ir, stderr, status = run_cli('--emit-llvm', '-e', code)
      assert status.success?, stderr
      assert_includes ir, 'call i32 @nat_llvm_const_checked'
    end
  end

  def test_autoload_shares_require_state_and_preserves_caller_locals
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'shared.rb')
      File.write(
        file,
        '$autoload_runs = ($autoload_runs || 0) + 1; local = :loaded; LazyFirst = 1; LazySecond = 2; return',
      )
      assert_program(<<~RUBY, "[2, 1]\nfalse\n1\n:caller\n")
        local = :caller
        autoload :LazyFirst, #{file.inspect}
        autoload :LazySecond, #{file.inspect}
        p [LazySecond, LazyFirst]
        p require(#{file.inspect})
        p $autoload_runs
        p local
      RUBY
    end
  end

  def test_recursive_require
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      a, b = %w[a.rb b.rb].map { |name| File.join(dir, name) }
      File.write(a, "require_relative 'b'; puts 'a'")
      File.write(b, "require_relative 'a'; puts 'b'")
      assert_program("require #{a.inspect}", "b\na\n")
    end
  end

  def test_invalid_ir_reports_an_error_without_aborting
    require_relative '../../lib/natalie/compiler/backends/llvm_backend'
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    error =
      assert_raises(Natalie::Compiler::CompileError) do
        Natalie::Compiler::LlvmBackend::Native.new.emit_object('invalid llvm ir', '/unused.o')
      end
    assert_includes error.message, 'expected top-level entity'
  end

  def test_verifier_rejects_invalid_ssa_without_aborting
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    ir = <<~LLVM
      define i64 @bad() {
      entry:
        br label %other
      other:
        %x = add i64 1, %x
        ret i64 %x
      }
    LLVM
    error =
      assert_raises(Natalie::Compiler::CompileError) do
        Natalie::Compiler::LlvmBackend::Native.new.emit_object(ir, '/unused.o')
      end
    assert_includes error.message, 'Only PHI nodes may reference their own value'
  end

  def test_native_emitter_recovers_from_parser_verifier_and_emission_errors
    stdout, stderr, status = run_cli('test/support/llvm/native_errors.rb')
    assert status.success?, stderr
    assert_equal "LLVM native error recovery passed\n", stdout
    assert_empty stderr
  end
end
