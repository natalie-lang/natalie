require_relative '../support/runtime_test_helper'
require 'pty'
require 'timeout'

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

      output, status = run_terminal(program, inputrc)
      assert status.success?, output
      assert_includes output, 'edited="hello" history="hello"'
    end
  end

  private

  def run_terminal(program, inputrc)
    output = +''.b
    status = nil
    env = { 'TERM' => 'xterm-256color', 'INPUTRC' => inputrc }
    PTY.spawn(env, program) do |reader, writer, pid|
      cursor_responses = 0
      sent_line = false
      begin
        Timeout.timeout(30) do
          loop do
            output << reader.readpartial(4096)
            requests = output.scan("\e[6n").length
            while cursor_responses < requests
              writer.write("\e[1;1R")
              cursor_responses += 1
            end
            if !sent_line && output.include?('prompt> ')
              writer.write("hellx\x7fo\r")
              sent_line = true
            end
          end
        end
      rescue EOFError, Errno::EIO
        _, status = Process.wait2(pid)
      rescue PTY::ChildExited => error
        status = error.status
      ensure
        unless status
          begin
            Process.kill('KILL', pid)
            Process.wait(pid)
          rescue Errno::ESRCH, Errno::ECHILD
          end
        end
      end
    end
    [output, status]
  end
end
