require 'minitest/autorun'
require 'tmpdir'
require_relative '../support/nat_binary'
require_relative '../support/command'

class NativeHelpersTest < Minitest::Test
  def test_inline_cpp_macros_are_rejected
    %w[
      __inline__
      __call__
      __function__
      __define_method__
      __bind_method__
      __bind_static_method__
      __alloc_func__
      __cxx_flags__
    ].each do |macro|
      error =
        assert_raises(Command::Error) { Command.new(NAT_BINARY, '-e', "require 'natalie/inline'; #{macro} 'x'").run }
      assert_includes error.to_s, "#{macro} (inline C++) is no longer supported"
    end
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
