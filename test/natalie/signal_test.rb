require_relative '../spec_helper'

describe 'Signal.trap' do
  it 'runs a handler on the main thread while it is asleep' do
    receiver = nil
    previous =
      Signal.trap(:USR1) do
        receiver = Thread.current
        receiver.wakeup
      end

    sender =
      Thread.new do
        sleep 0.02
        Process.kill(:USR1, Process.pid)
      end

    sleep
    sender.join
    receiver.should equal(Thread.main)
  ensure
    Signal.trap(:USR1, previous)
  end
end
