require 'minitest/autorun'
require 'open3'
require 'tmpdir'
require_relative 'nat_binary'

module RuntimeTestHelper
  ROOT = File.expand_path('../..', __dir__)

  def run_cli(*args, env: {}, chdir: ROOT)
    Open3.capture3(env, NAT_BINARY, *args, chdir:)
  end

  def assert_program(code, expected)
    stdout, stderr, status = run_cli('-e', code)
    assert status.success?, stderr
    assert_equal expected, stdout
    assert_empty stderr
  end
end
