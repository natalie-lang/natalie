require_relative '../spec_helper'

describe 'range' do
  it 'traces both endpoints of a copied range across collection' do
    build = -> { Range.new(String.new('start'), String.new('stop'), true).dup }
    range = build.call
    GC.start
    range.begin.should == 'start'
    range.end.should == 'stop'
    range.exclude_end?.should == true
  end

  it 'keeps initialized subclass bounds even though the instance is mutable' do
    range = Class.new(Range).new(1, 2)
    range.should_not.frozen?
    -> { range.send(:initialize, 3, 4) }.should raise_error(NameError)
    [range.begin, range.end].should == [1, 2]
  end

  it 'leaves bounds unset after failed validation so initialization can be retried' do
    range = Range.allocate
    -> { range.send(:initialize, Object.new, Object.new, true) }.should raise_error(ArgumentError)
    [range.begin, range.end, range.exclude_end?].should == [nil, nil, false]
    range.send(:initialize, 3, 4, true)
    [range.begin, range.end, range.exclude_end?].should == [3, 4, true]
  end

  it 'compares recursive ranges through their endpoints' do
    endpoint =
      Class.new do
        attr_accessor :range

        def <=>(other)
          0
        end

        def ==(other)
          range == other.range
        end

        alias eql? ==
      end
    left = endpoint.new
    right = endpoint.new
    left.range = left..1
    right.range = right..1
    (left.range == right.range).should == true
    left.range.eql?(right.range).should == true
    right.range = right..1.0
    (left.range == right.range).should == true
    left.range.eql?(right.range).should == false
  end

  it 'formats a recursive endpoint without reentering the same range' do
    endpoint_class =
      Class.new do
        attr_accessor :range

        def <=>(other)
          0
        end

        def inspect
          range.inspect
        end
      end
    endpoint = endpoint_class.new
    endpoint.range = endpoint...endpoint
    endpoint.range.inspect.should == '(... ... ...)...(... ... ...)'
  end

  it 'can be created with .. syntax' do
    r = 1..10
    r.should be_kind_of(Range)
    r.begin.should == 1
    r.end.should == 10
    r.exclude_end?.should == false
    r = 'a'..'z'
    r.should be_kind_of(Range)
    r.begin.should == 'a'
    r.end.should == 'z'
    r.exclude_end?.should == false
  end

  it 'can be created with ... syntax' do
    r = 1...10
    r.should be_kind_of(Range)
    r.begin.should == 1
    r.end.should == 10
    r.exclude_end?.should == true
    r = 'a'...'z'
    r.should be_kind_of(Range)
    r.begin.should == 'a'
    r.end.should == 'z'
    r.exclude_end?.should == true
  end

  it 'can be created with Range#new' do
    r = Range.new(1, 10)
    r.should be_kind_of(Range)
    r.begin.should == 1
    r.end.should == 10
    r.exclude_end?.should == false
    r = Range.new(1, 10, true)
    r.should be_kind_of(Range)
    r.begin.should == 1
    r.end.should == 10
    r.exclude_end?.should == true
    r = Range.new('a', 'z')
    r.should be_kind_of(Range)
    r.begin.should == 'a'
    r.end.should == 'z'
  end

  describe '#begin' do
    it 'returns the beginning' do
      r = 1..10
      r.begin.should == 1
    end
  end

  describe '#first' do
    it 'returns the beginning' do
      r = 1..10
      r.first.should == 1
    end
  end

  describe 'iteration' do
    it 'stops without calling succ after a block breaks' do
      item = Object.new
      def item.succ
        raise 'unexpected successor'
      end
      result = (item..).each { |seen| break seen }
      result.should equal(item)
    end

    it 'advances across the immediate Integer boundary' do
      start = 2**62 - 2
      expected = [start, start + 1, start + 2, start + 3]
      (start...(start + 4)).to_a.should == expected
      (start..).first(4).should == expected
    end

    it 'applies the upper bound to each integer in a mixed numeric range' do
      (1...2.5).to_a.should == [1, 2]
      (1..-Float::INFINITY).to_a.should == []
      (1...Rational(5, 2)).to_a.should == [1, 2]
    end

    it 'uses the sign of a comparison and stops if a successor is incomparable' do
      item_class =
        Struct.new(:number) do
          def <=>(other)
            number == 5 ? nil : 7 * (number <=> other.number)
          end

          def succ
            self.class.new(number + 2)
          end
        end
      (item_class.new(1)..item_class.new(2)).to_a.map(&:number).should == [1]
      (item_class.new(1)..item_class.new(6)).to_a.map(&:number).should == [1, 3]
    end
  end

  describe '#step and #%' do
    it 'uses the stride on text ranges and preserves the receiver' do
      range = 'a'..'g'
      range.step(2).to_a.should == %w[a c e g]
      range.%(2).to_a.should == %w[a c e g]
      range.step(0).to_a.should == ['a']
      range.step(2) { |_| }.should equal(range)
    end

    it 'returns the receiver when the arithmetic step points away from the end' do
      range = 1..3
      range.step(-1) { raise 'unexpected value' }.should equal(range)
      range.%(-1) { raise 'unexpected value' }.should equal(range)
      values = []
      (3..3).step(-1) { |item| values << item }
      values.should == [3]
    end

    it 'propagates a block exit through both step paths' do
      (1..10).step(2) { |item| break item if item > 2 }.should == 3
      ('a'..'z').step(2) { |item| break item if item > 'b' }.should == 'c'
    end
  end

  describe '#end' do
    it 'returns the ending' do
      r = 1..10
      r.end.should == 10
    end
  end

  describe '#bsearch' do
    it 'searches both ends of the full signed native integer domain' do
      lower = -(2**63)
      upper = 2**63 - 1
      range = lower..upper

      range.bsearch { |value| value >= lower }.should == lower
      range.bsearch { |value| value >= upper }.should == upper
      (upper..upper).bsearch { 1 }.should be_nil
    end

    it 'never yields the upper endpoint of an exclusive range' do
      (1...1).bsearch { raise 'unexpected probe' }.should be_nil
      (0.0...1.0).bsearch { |value|
        raise 'unexpected probe' if value == 1.0
        false
      }.should be_nil
    end

    it 'searches bounded ranges with endpoints outside the native integer domain' do
      base = -(2**120)
      target = base + 47
      range = base...(base + 100)

      range.bsearch { |value| value >= target }.should == target
      range.bsearch { |value| target <=> value }.should == target
      range.bsearch { |value| value >= range.end }.should be_nil
    end

    it 'expands beginless and endless searches past the native integer domain' do
      limit = 2**100
      (0..).bsearch { |value| value >= limit }.should == limit
      (..0).bsearch { |value| value >= -limit }.should == -limit
      (limit..).bsearch { |value| (limit + 42) <=> value }.should == limit + 42
    end

    it 'returns an exact match while establishing a boundary' do
      [[(10..), 11], [(..10), 9]].each do |range, expected|
        probes = []
        result =
          range.bsearch do |value|
            probes << value
            0
          end
        result.should == expected
        probes.should == [expected]
      end
    end

    it 'retains a true bracketing probe for a fixnum range' do
      probes = []
      result =
        (0..).bsearch do |value|
          probes << value
          probes.size == 1
        end
      result.should == 1
    end

    it 'raises when neither endpoint establishes a numeric search' do
      -> { Range.new(nil, nil).bsearch }.should raise_error(TypeError, "can't do binary search for NilClass")
    end
  end

  describe '#last' do
    it 'returns the ending' do
      r = 1..10
      r.last.should == 10
    end

    it 'extracts a small tail from a large integer range' do
      upper = 2**100
      (1..upper).last(3).should == [upper - 2, upper - 1, upper]
      (1...upper).last(2).should == [upper - 2, upper - 1]
    end

    it 'uses the beginning when the requested count exceeds the integer range' do
      lower = -(2**100)
      (lower...(lower + 2)).last(5).should == [lower, lower + 1]
      (lower...lower).last(5).should == []
    end
  end

  describe '#exclude_end?' do
    it 'returns true if the ending is excluded' do
      r = 1...10
      r.exclude_end?.should == true
      r = Range.new(1, 10, true)
      r.exclude_end?.should == true
      r = Range.new(1, 10, Object.new)
      r.exclude_end?.should == true
    end

    it 'returns false if the ending is not excluded' do
      r = 1..10
      r.exclude_end?.should == false
      r = Range.new(1, 10)
      r.exclude_end?.should == false
      r = Range.new(1, 10, false)
      r.exclude_end?.should == false
    end
  end

  describe '#to_a' do
    it 'returns the range expanded to an array' do
      r = 1..10
      r.to_a.should == [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
      r = 1...10
      r.to_a.should == [1, 2, 3, 4, 5, 6, 7, 8, 9]
      r = 'a'..'d'
      r.to_a.should == %w[a b c d]
      r = 'a'...'d'
      r.to_a.should == %w[a b c]
    end

    it 'handles strings' do
      r = 'a'..'z'
      r.to_a.should == %w[a b c d e f g h i j k l m n o p q r s t u v w x y z]
      r = 'z'..'a'
      r.to_a.should == []
      r = 'a'..'a'
      r.to_a.should == ['a']
      r = 'a'...'z'
      r.to_a.should == %w[a b c d e f g h i j k l m n o p q r s t u v w x y]
      r = 'z'...'a'
      r.to_a.should == []
      r = 'a'...'a'
      r.to_a.should == []
    end
  end

  describe '#each' do
    it 'calls the block for each item in the range' do
      items = []
      (1..10).each { |i| items << i }
      items.should == [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
      items = []
      (1...10).each { |i| items << i }
      items.should == [1, 2, 3, 4, 5, 6, 7, 8, 9]
      items = []
      ('a'..'d').each { |i| items << i }
      items.should == %w[a b c d]
    end

    it 'has empty range when first less than last' do
      items = []
      (0...0).each { |i| items << i }
      items.should == []
      items = []
      (0...-10).each { |i| items << i }
      items.should == []
    end

    it 'handles strings' do
      ary = ->(r) do
        a = []
        r.each { |i| a << i }
        a
      end
      r = 'a'..'z'
      ary.(r).should == %w[a b c d e f g h i j k l m n o p q r s t u v w x y z]
      r = 'z'..'a'
      ary.(r).should == []
      r = 'a'..'a'
      ary.(r).should == ['a']
      r = 'a'...'z'
      ary.(r).should == %w[a b c d e f g h i j k l m n o p q r s t u v w x y]
      r = 'z'...'a'
      ary.(r).should == []
      r = 'a'...'a'
      ary.(r).should == []
    end
  end

  describe '#inspect' do
    it 'returns range syntax' do
      (1..10).inspect.should == '1..10'
      (1...10).inspect.should == '1...10'
      ('a'..'z').inspect.should == '"a".."z"'
      ('a'...'z').inspect.should == '"a"..."z"'
    end
  end

  describe '#==' do
    it 'returns true if the ranges are equal' do
      (('a'..'d') == ('a'..'d')).should == true
      ((1..10) == (1..10)).should == true
      ((1...10) == (1...10)).should == true
      x = 10
      y = 20
      ((10..20) == (x..y)).should == true
    end

    it 'returns false if the ranges are not equal' do
      (('a'..'d') == ('a'..'e')).should == false
      (('a'..'d') == ('a'...'d')).should == false
      ((1..10) == (1..9)).should == false
      ((1..10) == (1...10)).should == false
      ((1...10) == (1..10)).should == false
    end
  end

  describe '#===' do
    it 'returns true if the argument is in the range' do
      ((1..10) === 1).should == true
      ((1..10) === 5).should == true
      ((1..10) === 10).should == true
    end

    it 'returns false if the argument is not in the range' do
      ((1..10) === 0).should == false
      ((1..10) === 11).should == false
      ((1...10) === 10).should == false
    end

    it 'returns true if the given string is between the first and last item of the range' do
      r = 'a'..'z'
      (r === 'a').should == true
      (r === 'aa').should == true
    end
  end

  describe '#include?' do
    it 'compares arbitrary precision integers without narrowing them' do
      start = 2**100
      finish = start + 2
      (start..finish).include?(finish).should == true
      (start...finish).member?(finish).should == false
      (start..finish).member?(start - 1).should == false
    end

    it 'raises for beginless and endless text ranges' do
      -> { ('a'..).include?('b') }.should raise_error(TypeError)
      -> { (..:z).member?(:a) }.should raise_error(TypeError)
    end

    it 'requires a numeric or time argument when both bounds are missing' do
      range = Range.new(nil, nil)
      range.include?(2**100).should == true
      range.include?(Time.at(0)).should == true
      -> { range.include?('a') }.should raise_error(TypeError)
    end

    it 'returns true if the given string is in the range with end' do
      r = 'a'..'z'
      r.include?('a').should == true
      r.include?('z').should == true
      r.include?('aa').should == false
    end

    it 'returns true if the given string is in the range without' do
      r = 'a'...'z'
      r.include?('a').should == true
      r.include?('z').should == false
      r.include?('aa').should == false
    end

    it 'returns true if the given number is in the range with end' do
      r = 1..10
      r.include?(9).should == true
      r.include?(9.9).should == true
      r.include?(10).should == true
      r.include?(10.0).should == true
      r.include?(11).should == false
      r.include?(10.1).should == false
    end

    it 'returns true if the given number is in the range without' do
      r = 1...10
      r.include?(9).should == true
      r.include?(9.9).should == true
      r.include?(10).should == false
      r.include?(10.0).should == false
      r.include?(11).should == false
      r.include?(10.1).should == false
    end

    it 'checks for endless ranges correctly' do
      (1..).include?(-1).should == false
      (1..).include?(10).should == true
      (..1).include?(-1).should == true
      (..1).include?(10).should == false
    end
  end

  describe 'min' do
    it 'returns beginning if end and begin are equal' do
      x = mock('x')
      (x..x).min.should == x
    end

    it 'uses <=> to compare end and min' do
      x = mock('x')
      x.should_receive(:<=>).at_least(1).times.and_return(1)
      (x..2).min.should == nil
    end
  end

  describe 'max' do
    it 'returns end if begin and end are equal' do
      x = mock('x')
      (x..x).max.should == x
    end

    it 'uses <=> to compare begin and max' do
      x = mock('x')
      y = mock('y')
      y.should_receive(:<=>).at_least(1).times.and_return(1)
      (y..x).max.should == nil
    end
  end
end
