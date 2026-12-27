require_relative '../spec_helper'

describe 'Fiber' do
  it 'works' do
    result = []
    f1 =
      Fiber.new do |*args|
        result << args
        result << 123
        result << Fiber.yield(6, 7)
        result << 456
        :end1
      end

    f2 =
      Fiber.new do |*args|
        result << args
        result << 'abc'
        result << Fiber.yield(8, 9)
        result << 'def'
        :end2
      end

    result << f1.resume(1, 2)
    result << f2.resume(3)
    result << f1.resume(4)
    result << f2.resume(5)
    result << 789

    result.should == [[1, 2], 123, [6, 7], [3], 'abc', [8, 9], 4, 456, :end1, 5, 'def', :end2, 789]
  end

  it 'bubbles up errors' do
    f = Fiber.new { raise 'error' }

    -> { f.resume }.should raise_error(StandardError, 'error')

    # fiber is now dead:
    -> { f.resume }.should raise_error(FiberError, /dead fiber called|attempt to resume a terminated fiber/)
  end

  it 'can be resumed from another fiber' do
    f2 = Fiber.new { Fiber.yield 'hi from f2' }

    f = Fiber.new { Fiber.yield f2.resume }

    f.resume.should == 'hi from f2'
  end

  it 'forwards a large argument frame after collection while suspended' do
    receiver =
      Class
        .new do
          def relay(...)
            Fiber.yield :paused
            receive(...)
          end

          def receive(*values, **keywords)
            [values, keywords]
          end
        end
        .new

    fiber = Fiber.new { receiver.relay(*Array.new(256) { |index| "value #{index}" }, marker: +'kept') }

    fiber.resume.should == :paused
    GC.start
    values, keywords = fiber.resume
    values.should == Array.new(256) { |index| "value #{index}" }
    keywords.should == { marker: 'kept' }
  end

  it 'raises an error when attempting to yield from the main fiber' do
    -> { Fiber.yield 'foo' }.should raise_error(
                 FiberError,
                 /can't yield from root fiber|attempt to yield on a not resumed fiber/,
               )
  end
end

describe 'Fiber exits' do
  def return_from_fiber
    Fiber.new { return 1 }.resume
    :not_returned
  end

  it 'raises LocalJumpError for a return out of the fiber' do
    -> { return_from_fiber }.should raise_error(LocalJumpError, 'unexpected return')
  end

  it 'keeps its values across a collection while it runs' do
    fiber =
      Fiber.new do |x|
        GC.start
        y = Fiber.yield(x.to_s * 2)
        GC.start
        y.to_s * 3
      end
    fiber.resume(1).should == '11'
    GC.start
    fiber.resume(2).should == '222'
  end
end
