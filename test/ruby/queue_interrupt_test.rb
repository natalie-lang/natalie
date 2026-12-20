require 'minitest/autorun'
require_relative '../support/nat_binary'
require_relative '../support/command'

class QueueInterruptTest < Minitest::Test
  def test_nonblocking_pop_defers_on_blocking_interrupts
    code = <<~RUBY
      queue = Queue.new
      ready = Queue.new
      result = []
      worker = Thread.new do
        begin
          Thread.handle_interrupt(RuntimeError => :on_blocking) do
            begin
              ready << true
              Thread.pass until Thread.pending_interrupt?
              queue.pop(true)
            rescue ThreadError
              result << :empty
            rescue RuntimeError
              result << :interrupted
            end
          end
        rescue RuntimeError
          result << :deferred
        end
      end
      ready.pop
      worker.raise 'deferred interrupt'
      worker.join
      p result
    RUBY
    output = Command.new(NAT_BINARY, '-e', code, timeout: 120).run
    assert_equal ['[:empty, :deferred]'], output.lines.map(&:strip).reject(&:empty?)
  end
end
