require_relative '../spec_helper'

def with_nested_interrupt_masks(depth, &block)
  if depth.zero?
    block.call
  else
    Thread.handle_interrupt(RuntimeError => :never) { with_nested_interrupt_masks(depth - 1, &block) }
  end
end

describe 'Thread interrupt storage' do
  it 'preserves grown mask stacks across GC and unwinds them after delivery' do
    reached = false
    -> do
      with_nested_interrupt_masks(32) do
        GC.start
        Thread.current.raise(RuntimeError, 'deferred')
        reached = true
      end
    end.should raise_error(RuntimeError, 'deferred')
    reached.should == true
    Thread.pending_interrupt?.should == false
    Thread.handle_interrupt(RuntimeError => :immediate) { :unmasked }.should == :unmasked
  end

  it 'preserves a grown pending queue across GC and delivers it in order' do
    delivered =
      Thread
        .new do
          messages = []
          Thread.handle_interrupt(RuntimeError => :never) do
            32.times { |index| Thread.current.raise(RuntimeError, index.to_s) }
            GC.start
            32.times do
              begin
                Thread.handle_interrupt(RuntimeError => :immediate) {}
              rescue RuntimeError => error
                messages << error.message
              end
            end
            Thread.pending_interrupt?.should == false
          end
          messages
        end
        .value
    delivered.should == (0...32).map(&:to_s)
    GC.start
  end
end
