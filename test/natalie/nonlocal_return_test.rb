require_relative '../spec_helper'

describe 'non-local return targets' do
  it 'returns from the invocation that created the proc and runs intervening ensures' do
    receiver = Object.new
    def receiver.recurse(events, callback = nil)
      if callback
        callback.call
      else
        recurse(events, proc { return :outer })
        :fell_through
      end
    ensure
      events << (callback ? :inner : :outer)
    end

    events = []
    receiver.recurse(events).should == :outer
    events.should == %i[inner outer]
  end

  it 'raises inside the proc after its defining invocation has ended' do
    receiver = Object.new
    def receiver.with_callback(callback = nil)
      return callback.call if callback

      proc do
        return :invalid
      rescue LocalJumpError => error
        [error.message, error.exit_value]
      end
    end

    callback = receiver.with_callback
    GC.start
    receiver.with_callback(callback).should == ['unexpected return', :invalid]
  end

  it 'returns from the outer invocation of a recursive lambda passed as a block' do
    receiver = Object.new
    body = nil
    body =
      lambda do |callback = nil|
        if callback
          callback.call
        else
          receiver.instance_exec(proc { return :outer }, &body)
          :fell_through
        end
      end

    receiver.instance_exec(&body).should == :outer
  end

  it 'handles both return and break from a lambda passed as a block' do
    callback = ->(return_first) do
      return :returned if return_first
      break :broken
    end

    Object.new.instance_exec(true, &callback).should == :returned
    Object.new.instance_exec(false, &callback).should == :broken
  end

  it 'passes a return through a define_method body that has its own return' do
    klass =
      Class.new do
        define_method(:invoke) do |callback = nil|
          callback.call if callback
          return :local
        end

        def outer
          invoke(proc { return :outer })
          :fell_through
        end
      end

    receiver = klass.new
    receiver.invoke.should == :local
    receiver.outer.should == :outer
  end

  it 'runs ensure without invoking rescue for a valid return' do
    receiver = Object.new
    def receiver.return_through_rescue(events)
      [1].each { return :returned }
    rescue LocalJumpError
      events << :rescued
    ensure
      events << $!
    end

    events = []
    receiver.return_through_rescue(events).should == :returned
    events.should == [nil]
  end

  it 'raises at the return site in another fiber while the defining invocation is active' do
    receiver = Object.new
    def receiver.return_across_fibers
      callback =
        proc do
          return :invalid
        rescue LocalJumpError => error
          [error.message, error.exit_value]
        end
      Fiber.new { callback.call }.resume
    end

    receiver.return_across_fibers.should == ['unexpected return', :invalid]
  end
end
