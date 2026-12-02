require_relative '../spec_helper'

describe 'Fiber#transfer' do
  it 'passes arguments in both directions and can switch back to the root of another thread' do
    Thread
      .new do
        root = Fiber.current
        fiber =
          Fiber.new do |first, second|
            resumed_with = root.transfer(first, second)
            [Fiber.current, resumed_with]
          end
        fiber.transfer(:first, :second).should == %i[first second]
        fiber.transfer(:again).should == [fiber, :again]
        fiber.alive?.should be_false
      end
      .value
  end

  it 'can transfer to the current fiber with zero, one, or many arguments' do
    Fiber.current.transfer.should be_nil
    Fiber.current.transfer(:one).should == :one
    Fiber.current.transfer(:one, :two).should == %i[one two]
  end

  it 'returns to the root when a fiber with no resumer finishes' do
    leaf = Fiber.new { :leaf }
    runner = Fiber.new { [leaf.transfer, :runner] }

    runner.transfer.should == :leaf
    runner.transfer(:continue).should == %i[continue runner]
  end

  it 'follows the resume chain from the root when a transferred fiber finishes' do
    events = []
    outer =
      Fiber.new do
        middle =
          Fiber.new do
            Fiber
              .new do
                Fiber.new { events << :leaf }.transfer
                events << :inner
              end
              .resume
            events << :middle
          end
        middle.transfer
        events << :outer
      end

    outer.resume
    events.should == %i[leaf outer]
  end

  it 'delivers an uncaught exception to the fiber waiting for the result' do
    error = RuntimeError.new('raised on a different fiber')
    target = Fiber.new { raise error }
    runner =
      Fiber.new do
        begin
          target.transfer
        rescue RuntimeError => caught
          caught
        end
      end

    runner.resume.should equal(error)
    target.alive?.should be_false
  end

  it 'keeps the suspended stack and its arguments reachable during GC' do
    root = Fiber.current
    fiber =
      Fiber.new do |arg|
        root.transfer(:waiting)
        arg << ' after transfer'
      end

    fiber.transfer(String.new('reachable')).should == :waiting
    GC.start
    fiber.transfer.should == 'reachable after transfer'
  end

  it 'keeps the root stack of a suspended thread reachable during GC' do
    ready = Queue.new
    proceed = Queue.new
    worker =
      Thread.new do
        root = Fiber.current
        value = String.new('root local')
        fiber =
          Fiber.new do
            ready.push(true)
            proceed.pop
            root.transfer
          end

        fiber.transfer
        value << ' survived'
      end

    ready.pop
    GC.start
    proceed.push(true)
    worker.value.should == 'root local survived'
  end

  it 'passes keyword arguments when starting a fiber' do
    fiber = Fiber.new { |color:| color }
    fiber.transfer(color: :red).should == :red
  end

  it 'rejects transfers to yielding, resuming, dead, and foreign-thread fibers' do
    fiber = Fiber.new { Fiber.yield :ready }
    fiber.resume.should == :ready
    -> { fiber.transfer }.should raise_error(FiberError, /yielding fiber/)

    root = Fiber.current
    -> { Fiber.new { root.transfer }.resume }.should raise_error(FiberError, /resuming fiber/)

    foreign = Fiber.new {}
    Thread.new { -> { foreign.transfer }.should raise_error(FiberError, /across threads/) }.value
    fiber.resume
    -> { fiber.transfer }.should raise_error(FiberError, /dead fiber/)
  end

  it 'rejects yielding or resuming when the fiber was entered by transfer' do
    root = Fiber.current
    fiber =
      Fiber.new do
        -> { Fiber.yield }.should raise_error(FiberError, /not resumed fiber/)
        root.transfer(:waiting)
      end

    fiber.transfer.should == :waiting
    -> { fiber.resume }.should raise_error(FiberError, /transferring fiber/)
    fiber.transfer
  end
end
