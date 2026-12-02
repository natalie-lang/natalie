require_relative '../spec_helper'

class Thing
  include Enumerable

  def each
    yield 1
    yield 2
    yield 3
  end
end

class YieldMultiple
  include Enumerable

  def each
    yield 1, 2
    yield 3, 4
  end
end

describe 'Enumerator::ArithmeticSequence' do
  it 'formats a Numeric receiver through its Ruby string conversion' do
    measure =
      Class.new(Numeric) do
        def to_s
          'meter'
        end
      end
    measure.new.step(5, 2).inspect.should == '(meter.step(5, 2))'
    ((1...5) % 2).inspect.should == '((1...5).%(2))'
  end

  it 'compares sequence fields even when their hashes collide' do
    measure =
      Class.new(Numeric) do
        attr_reader :amount

        def initialize(amount)
          @amount = amount
        end

        def ==(other)
          other.is_a?(self.class) && amount == other.amount
        end

        def hash
          17
        end
      end

    first = measure.new(1).step
    different = measure.new(2).step
    equivalent = measure.new(1).step
    first.hash.should == different.hash
    (first == different).should == false
    first.eql?(different).should == false
    first.eql?(equivalent).should == true
    { first => :present }[equivalent].should == :present
    (1.step(4) == 1.0.step(4)).should == true
  end

  it 'indexes the tail of a large descending integer sequence' do
    first = 2**100
    sequence = (first...0).step(-3)
    sequence.last.should == 1
    sequence.last(3).should == [7, 4, 1]
    1.step(3).last(2**70).should == [1, 2, 3]
  end

  it 'handles an empty tail, a descending float tail, and an endless sequence' do
    (1..0).step.last.should be_nil
    (1..0).step.last(3).should == []
    (2..-2).step(-0.75).last(3).should == [-0.25, -1.0, -1.75]
    -> { (1..).step.last }.should raise_error(RangeError)
    -> { (1..Float::INFINITY).step.last(0) }.should raise_error(FloatDomainError)
  end

  it 'keeps an exclusive float endpoint out of the size and iteration' do
    inclusive = (0.0..0.3).step(0.1)
    exclusive = (0.0...0.3).step(0.1)
    descending = (0.0...-0.3).step(-0.1)
    inclusive.size.should == 4
    inclusive.to_a.should == [0.0, 0.1, 0.2, 0.3]
    exclusive.size.should == 3
    exclusive.to_a.should == [0.0, 0.1, 0.2]
    descending.size.should == 3
    descending.to_a.should == [0.0, -0.1, -0.2]
  end

  it 'reports an infinite size when a finite step stays at an infinite start' do
    sequence = (Float::INFINITY..1).step(-1)
    sequence.size.should == Float::INFINITY
    sequence.take(2).should == [Float::INFINITY, Float::INFINITY]
    (Float::INFINITY..1).step.size.should == 0
    identical = (Float::INFINITY..Float::INFINITY).step
    -> { identical.size }.should raise_error(FloatDomainError)
    identical.take(2).should == []
  end

  it 'uses an exact count across the immediate Integer boundary' do
    first = 2**62 - 1
    last = first + 3
    first.step(last).size.should == 4
    first.step(last).to_a.should == [first, first + 1, first + 2, last]
    (first...last).step.to_a.should == [first, first + 1, first + 2]
    (last...first).step(-1).to_a.should == [last, last - 1, last - 2]
    (0..2**100).step(3).size.should == 2**100 / 3 + 1
  end

  it 'yields one value with an infinite step and no endpoint' do
    sequences = [1.step(by: Float::INFINITY), (1..).step(Float::INFINITY)]
    sequences.each do |sequence|
      sequence.size.should == 1
      sequence.next.should == 1.0
      -> { sequence.next }.should raise_error(StopIteration)
      sequence.to_a.should == [1.0]
    end
  end

  it 'propagates block exits through the arithmetic loop' do
    events = []
    result =
      1
        .step(5, 2)
        .each do |item|
          begin
            break item if item == 3
            events << item
          ensure
            events << :ensure
          end
        end
    result.should == 3
    events.should == [1, :ensure, :ensure]
  end
end

describe 'Enumerator' do
  it 'works for infinite sequences' do
    fib =
      Enumerator.new do |y|
        a = b = 1
        loop do
          y << a
          a, b = b, a + b
        end
      end

    fib.take(5).should == [1, 1, 2, 3, 5]
    fib.take(10).should == [1, 1, 2, 3, 5, 8, 13, 21, 34, 55]
  end

  it 'works for finite sequences' do
    numbers =
      Enumerator.new do |y|
        y << 1
        y << 2
        y << 3
      end

    numbers.to_a.should == [1, 2, 3]
  end

  describe '#next' do
    it 'returns the next item yielded by the enumerator and moves the internal position forward' do
      numbers =
        Enumerator.new do |y|
          y << 1
          y << 2
          y << 3
          'this is ignored'
        end
      numbers.next.should == 1
      numbers.next.should == 2
      numbers.next.should == 3
      -> { numbers.next }.should raise_error(StopIteration)
    end

    it 'works for map' do
      e = Thing.new.map
      e.next.should == 1
      e.next.should == 2
      e.next.should == 3

      e.rewind
      r = e.each { |i| i * 2 }
      r.should == [2, 4, 6]
    end
  end

  describe '#peek' do
    it 'returns the next item yielded by the enumerator but does not move the internal position forward' do
      numbers =
        Enumerator.new do |y|
          y << 1
          y << 2
          y << 3
          'this is ignored'
        end
      numbers.peek.should == 1
      numbers.next
      numbers.peek.should == 2
      numbers.next
      numbers.peek.should == 3
      numbers.next
      -> { numbers.peek }.should raise_error(StopIteration)
    end
  end

  describe '#rewind' do
    it 'rewinds the sequence to the beginning' do
      numbers =
        Enumerator.new do |y|
          y << 1
          y << 2
          y << 3
          'this is ignored'
        end
      numbers.next
      numbers.next
      numbers.rewind
      numbers.next.should == 1
      numbers.next.should == 2
    end
  end

  it 'returns the final result' do
    t = Thing.new
    fail_proc = -> { 'result' }
    t.find(fail_proc) { |e| false }.should == 'result'
    t.find(fail_proc).each { |e| false }.should == 'result'
  end

  it 'should break' do
    x = 0
    e = loop
    e.each do
      x += 1
      break if x > 3
    end
    x.should == 4
  end

  it 'can be chained' do
    e = %i[a b].each_with_index
    e.to_a.should == [[:a, 0], [:b, 1]]

    r = %i[a b].each_with_index.map { |x, i| [x, i] }
    r.should == [[:a, 0], [:b, 1]]
  end

  it 'can yield multiple' do
    YieldMultiple.new.max.should == [3, 4]
  end

  describe 'Lazy' do
    it 'rewind enum before looping' do
      enum = (1..5).lazy
      select = enum.select { true }
      select.force.should == [1, 2, 3, 4, 5]
      enum.force.should == [1, 2, 3, 4, 5]
    end

    describe '#zip' do
      it 'not raise TypeError if argument converted by to_ary responds to :each' do
        class ArrayConvertible
          def to_ary
            []
          end
        end
        -> { [].lazy.zip(ArrayConvertible.new) }.should_not raise_error(TypeError)
      end
    end
  end

  describe 'ArithmeticSequence' do
    describe '#last' do
      it 'gets last possible float that the enumerator can find' do
        (1.0...1.2).step.last.should == 1.0
        (1.0...1.3).step(0.2).last.should == 1.2
        (1.0...3.2).step(0.1).last.should == 3.1
      end

      it 'converts result to float if begin or end are float' do
        (1..2.0).step.last.should == 2.0
        (1.0..2).step.last.should == 2.0
        (1..5).step(0.1).last.should == 5
      end

      it 'returns last n elements' do
        (1.0...1.2).step.last(1).should == [1.0]
        (1.0..1.2).step.last(1).should == [1.0]

        (1..5).step.last(10).should == [1, 2, 3, 4, 5]
        (1...5).step.last(5).should == [1, 2, 3, 4]
        (1..3).step.last(2).should == [2, 3]

        (1..2.0).step.last(2).should == [1.0, 2.0]
        (1..3).step(0.1).last(2).should == [2.9, 3.0]
        (1...3).step(0.1).last(2).should == [2.8, 2.9]
      end

      ruby_version_is ''...'3.4' do
        it 'raises if size is bignum and n is bignum' do
          -> { (1..bignum_value).step.last(bignum_value) }.should raise_error(
                       RangeError,
                       "bignum too big to convert into `long'",
                     )
        end
      end

      ruby_version_is '3.4' do
        it 'raises if size is bignum and n is bignum' do
          -> { (1..bignum_value).step.last(bignum_value) }.should raise_error(
                       RangeError,
                       "bignum too big to convert into 'long'",
                     )
        end
      end

      it 'raises ArgumentError if n is negative' do
        -> { (0..1).step.last(-1) }.should raise_error(ArgumentError, 'negative array size')
      end
    end

    describe 'next' do
      it 'works like a "normal" enumerator' do
        enum = (1..2).step
        enum.next.should == 1
        enum.next.should == 2
        -> { enum.next }.should raise_error(StopIteration)

        enum = (1...2).step
        enum.next.should == 1
        -> { enum.next }.should raise_error(StopIteration)
      end
    end
  end
end
