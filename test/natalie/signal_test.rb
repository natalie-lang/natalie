require_relative '../spec_helper'

describe 'Signal.trap' do
  it 'runs a handler on the main thread while it is asleep' do
    sender = nil
    previous = nil
    receiver =
      catch(:handled_signal) do
        previous = Signal.trap(:USR1) { throw :handled_signal, Thread.current }
        sender =
          Thread.new do
            Thread.pass until Thread.main.status == 'sleep'
            Process.kill(:USR1, Process.pid)
          end
        sleep 5
        nil
      end

    receiver.should equal(Thread.main)
    sender.join.should equal(sender)
  ensure
    sender.kill if sender&.alive?
    Signal.trap(:USR1, previous) if previous
  end
end
