require_relative '../support/runtime_test_helper'

class IOConsoleTest < Minitest::Test
  include RuntimeTestHelper

  def test_console_modes_and_readline_editing_in_a_terminal
    code = <<~'RUBY'
      require 'io/console'
      require 'io/console/size'
      require 'readline'

      raise 'Expected a default io-console gem' unless Gem.loaded_specs.fetch('io-console').default_gem?
      %w[reline readline].each do |name|
        raise "Expected a bundled #{name} gem" if Gem.loaded_specs.fetch(name).default_gem?
      end

      console = IO.console
      raise 'No console' unless console.is_a?(File) && console.tty? && console.equal?(IO.console)
      console.echo = true
      console.winsize = [30, 90]
      raise 'Wrong window size' unless IO.console_size == [30, 90]
      begin
        console.raw(intr: true) do |terminal|
          raise 'Expected raw mode' if terminal.echo?
          terminal.cooked { raise 'Expected cooked mode' unless terminal.echo? }
          raise 'Expected raw mode after nested cooked block' if terminal.echo?
          raise 'test exception'
        end
      rescue RuntimeError => error
        raise unless error.message == 'test exception'
      end
      raise 'Echo was not restored' unless console.echo?
      IO.console(:close)
      raise 'Console was not closed' unless console.closed?
      raise 'Console was not reopened' unless IO.console.tty?

      raise 'Expected Readline to use Reline' unless Readline.equal?(Reline)
      line = Readline.readline('prompt> ', true)
      puts "edited=#{line.inspect} history=#{Readline::HISTORY[-1].inspect}"
    RUBY

    Dir.mktmpdir('natalie-console-test') do |dir|
      program = File.join(dir, 'console-test')
      inputrc = File.join(dir, 'inputrc')
      File.write(inputrc, '')

      _, stderr, status = run_cli('-c', program, '-e', code)
      assert status.success?, stderr

      helper = File.expand_path('../support/console_pty.rb', __dir__)
      output, status = Open3.capture2e('ruby', helper, program, inputrc)
      assert status.success?, output
      assert_includes output, 'edited="hello" history="hello"'
    end
  end
end
