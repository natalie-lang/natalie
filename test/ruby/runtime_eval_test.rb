require_relative '../support/runtime_test_helper'

class RuntimeEvalTest < Minitest::Test
  include RuntimeTestHelper

  def test_eval_library_loader_rejects_embedded_null_bytes
    assert_program(<<~'CODE', "path name contains null byte\n")
      begin
        binding.send(:__run_eval, "/natalie-test-nonexistent.so\0suffix", false)
      rescue ArgumentError => error
        puts error.message
      end
    CODE
  end

  def test_eval_dispatches_gem_to_the_dsl_receiver
    assert_program(<<~'CODE', "example\n")
      dsl = Object.new
      def dsl.gem(name) = puts(name)
      dsl.instance_eval('gem "example"'.dup)
    CODE
  end

  def test_eval_in_a_captured_scope
    assert_program(<<~'CODE', "42\n43\n43\nsyntax error\n44\n")
      def capture
        x = 41
        [binding, -> { x }]
      end
      b, read = capture
      GC.start
      p eval('y = x += 1', b)
      p b.eval('x = y + 1')
      p read.call
      begin
        b.eval('(')
      rescue SyntaxError
        puts 'syntax error'
      end
      p b.eval('x += 1')
    CODE
  end

  def test_eval_checks_yield_in_the_captured_scope_before_running_the_body
    assert_program(<<~'CODE', "42\n44\nfalse\n")
      def capture
        binding
      end
      scope = capture { |value| value * 2 }
      p scope.eval('yield 21')
      p scope.eval('yield 22'.dup)
      touched = false
      begin
        eval('touched = true; yield'.dup)
      rescue SyntaxError
        p touched
      end
    CODE
  end

  def test_erb
    Dir.mktmpdir do |dir|
      path = File.join(dir, 'render.rb')
      File.write(path, <<~'CODE')
        require 'erb'
        def render(template, names)
          template.result(binding)
        end
        template = ERB.new('<% names.each do |name| %>Hi <%= name %>!<% end %>')
        puts render(template, ['Ruby', 'Natalie'])
        puts render(template, ['again'])
        puts ERB.new('<%= 6 * 7 %>').result
        puts ERB.new('<%= title %>').result_with_hash(title: 'Hello')
      CODE
      stdout, stderr, status = run_cli(path, chdir: dir)
      assert status.success?, stderr
      assert_equal "Hi Ruby!Hi Natalie!\nHi again!\n42\nHello\n", stdout
    end
  end

  def test_standalone_rejects_runtime_eval_at_compile_time
    Dir.mktmpdir do |dir|
      binary = File.join(dir, 'wat')
      ["x = 2; p eval('1 + x', binding)", 'eval(ARGV.first)'].each do |code|
        _, stderr, status = run_cli('-c', binary, '-e', code)
        refute status.success?
        assert_includes stderr, '-e:1: standalone eval requires a single string literal'
        refute File.exist?(binary)
      end
    end
  end

  def test_standalone_rejects_runtime_eval_in_required_files
    Dir.mktmpdir do |dir|
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, "def calculate(source)\n  eval(source)\nend")
      _, stderr, status = run_cli('-c', File.join(dir, 'app'), '-e', "require #{dependency.inspect}")
      refute status.success?
      assert_includes stderr, "#{dependency}:2: standalone eval requires a single string literal"
    end
  end

  def test_standalone_can_defer_runtime_eval_errors_in_required_files
    Dir.mktmpdir do |dir|
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, "def calculate(source)\n  eval(source)\nend")
      binary = File.join(dir, 'app')
      code = <<~RUBY
        require #{dependency.inspect}
        x = 40
        puts eval('x + 2')
        puts calculate(ARGV.first) unless ARGV.empty?
      RUBY
      _, stderr, status = run_cli('--defer-runtime-eval-errors', '-c', binary, '-e', code)
      assert status.success?, stderr
      assert_empty stderr
      File.unlink(dependency)

      stdout, stderr, status = Open3.capture3(binary)
      assert status.success?, stderr
      assert_equal "42\n", stdout
      assert_empty stderr

      stdout, stderr, status = Open3.capture3(binary, '1 + 2')
      refute status.success?
      assert_equal "42\n", stdout
      assert_includes stderr, 'eval() only works on static strings in standalone executables (TypeError)'
    end
  end

  def test_runtime_string_eval_scopes
    expected = <<~OUTPUT
      [Example, 40, 2, "example.rb", 12]
      [2, 42]
      [80, 3, "example.rb", 12]
      [3, 82]
      true
      [3, 42]
      :hello
    OUTPUT
    assert_program(<<~'CODE', expected)
      class Example
        VALUE = 40
      end
      local = 1
      code = 'local += 1; def answer; VALUE + 2; end; [self, VALUE, local, __FILE__, __LINE__]'
      p Example.class_eval(code, 'example.rb', 12)
      p [local, Example.new.answer]
      mod = Module.new
      mod.const_set(:VALUE, 80)
      p mod.module_eval(code, 'example.rb', 12).drop(1)
      p [local, Class.new { include mod }.new.answer]
      obj = Example.new
      source = '@n = local; def answer; @n; end; [self, @n]'
      p obj.instance_eval(source).first.equal?(obj)
      p [obj.answer, Example.new.answer]
      klass = Class.new
      klass.instance_eval('def greeting; :hello; end'.dup)
      p klass.greeting
    CODE
  end

  def test_literal_binding_eval_is_compiled_into_standalone_executables
    Dir.mktmpdir do |dir|
      binary = File.join(dir, 'app')
      code = <<~'CODE'
        def capture(x)
          [binding, -> { x }]
        end
        def update(scope)
          scope.eval('x += 1; y = x * 2')
        end
        b, read = capture(20)
        p update(b)
        p [read.call, b.eval('y')]
        x = 2
        p update(binding)
        p x
        p b.eval('3.times { x += 1 }; x')
        p b.eval('x')
        other = Object.new
        def other.eval(source)
          source
        end
        p other.eval('x')
      CODE
      _, stderr, status = run_cli('--disable-gems', '-c', binary, '-e', code)
      assert status.success?, stderr
      stdout, stderr, status = Open3.capture3(binary, chdir: dir)
      assert status.success?, stderr
      assert_equal "42\n[21, 42]\n6\n3\n24\n24\n\"x\"\n", stdout
    end
  end

  def test_standalone
    Dir.mktmpdir do |dir|
      path = File.join(dir, 'app.rb')
      binary = File.join(dir, 'app')
      File.write(path, <<~'CODE')
        x = 40
        p eval('x + 2')
        p binding.local_variable_get(:x)
        begin
          binding.public_send(:eval, ARGV.first)
        rescue TypeError => e
          puts e.message
        end
      CODE
      _, stderr, status = run_cli('--disable-gems', '-c', binary, path)
      assert status.success?, stderr
      stdout, stderr, status = Open3.capture3(binary, 'x += 1', chdir: dir)
      assert status.success?, stderr
      assert_equal "42\n40\neval() only works on static strings in standalone executables\n", stdout
    end
  end
end
