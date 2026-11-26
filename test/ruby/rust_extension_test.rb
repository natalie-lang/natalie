require 'minitest/autorun'
require_relative '../support/nat_binary'
require_relative '../support/command'

class RustExtensionTest < Minitest::Test
  def test_required_rust_file_is_compiled_and_linked
    output = Command.new(NAT_BINARY, 'test/support/rust_extension/program.rb').run
    assert_equal <<~OUTPUT, output.lines.reject { |line| line.strip.empty? }.join
      false
      "hello, world"
      "no greeting"
    OUTPUT
  end
end
