require_relative '../support/runtime_test_helper'

class RuntimeEvalTest < Minitest::Test
  include RuntimeTestHelper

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
