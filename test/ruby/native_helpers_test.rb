require 'minitest/autorun'
require 'tmpdir'
require_relative '../support/nat_binary'
require_relative '../support/command'

class NativeHelpersTest < Minitest::Test
  def test_native_macro_names_with_a_receiver_are_ruby_calls
    code = <<~RUBY
      def self.rust_call!(value)
        value
      end
      puts self.rust_call!(42)
    RUBY

    assert_equal "42\n", Command.new(NAT_BINARY, '-e', code).run
  end

  def test_cpp_extensions_are_rejected
    Dir.mktmpdir('natalie-cpp-extension') do |dir|
      path = File.join(dir, 'extension.cpp')
      File.write(path, '')
      error = assert_raises(Command::Error) { Command.new(NAT_BINARY, '-e', "require #{path.inspect}").run }
      assert_includes error.to_s, 'C++ extensions are no longer supported'
    end
  end
end
