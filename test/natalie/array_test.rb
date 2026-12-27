# frozen_string_literal: true

require_relative '../spec_helper'

updated_mri_arrays = mri_version_at_least?(4, 0, 10)

describe 'array' do
  it 'can be assigned from a splat (makes a copy)' do
    a = *[1, 2, 3]
    b = *a
    b.should == a
    b.object_id.should != a.object_id
  end

  it 'can be assigned from a splat of a single item' do
    a = 1
    b = *a
    b.should == [1]
  end

  it 'does not panic if a literal value raises an exception' do
    -> { a = [Array::FOO] }.should raise_error(NameError)
  end

  describe 'Array#reverse_each' do
    it 'skips removed elements when the block shrinks the receiver' do
      array = [0, 1, 2, 3, 4, 5]
      seen = []

      array.reverse_each do |value|
        seen << value
        array.pop(4) if value == 5
      end

      seen.should == [5, 1, 0]
    end
  end

  describe 'Array#map!' do
    it 'stores the result at the current index after the block clears the receiver' do
      array = [1, 2, 3]
      result =
        array.map! do |value|
          array.clear if value == 2
          value * 2
        end

      result.should equal(array)
      array.should == [nil, 4]
    end

    it 'checks for freezing before storing the block result' do
      array = [1, 2, 3]
      -> do
        array.map! do |value|
          array.freeze if value == 2
          value * 10
        end
      end.should raise_error(FrozenError)

      array.should == [10, 2, 3]
    end

    it 'keeps earlier results when a later block exits through ensure' do
      array = %w[first second third]
      ensured = []
      result =
        array.map! do |value|
          begin
            GC.start
            break :stopped if value == 'second'
            value.upcase
          ensure
            ensured << value
          end
        end

      result.should == :stopped
      array.should == %w[FIRST second third]
      ensured.should == %w[first second]
    end
  end

  describe 'destructive Array filters' do
    { select!: true, keep_if: true, reject!: false, delete_if: false }.each do |method, keep_truthy|
      it "preserves the unread tail when #{method} exits through ensure" do
        array = %w[discard keep exit unread]
        ensured = []
        result =
          catch(:stop) do
            array.send(method) do |element|
              begin
                GC.start
                throw :stop, :finished if element == 'exit'
                (element != 'discard') == keep_truthy
              ensure
                ensured << element
              end
            end
          end

        result.should == :finished
        array.should == %w[keep exit unread]
        ensured.should == %w[discard keep exit]
      end
    end

    it 'uses live indices when a filter block clears the receiver' do
      array = [0, 1, 2, 3]
      result =
        array.select! do |element|
          array.clear if element == 1
          element != 0
        end

      result.should equal(array)
      array.should == [1]
    end

    it 'reports a frozen receiver without losing the pending block exception' do
      array = [0, 1, 2]
      original = RuntimeError.new('from filter block')
      -> do
        array.reject! do |element|
          if element == 1
            array.freeze
            raise original
          end
          element == 0
        end
      end.should raise_error(FrozenError) { |error| error.cause.should equal(original) }

      array.should == [0, 1, 2]
    end
  end

  describe 'Array#sort!' do
    it 'sorts the original elements even when the comparator clears the receiver' do
      array = [4, 2, 3, 1]
      result =
        array.sort! do |left, right|
          array.clear
          left <=> right
        end

      result.should equal(array)
      array.should == [1, 2, 3, 4]
    end

    it 'raises if the comparator freezes the receiver' do
      array = [4, 2, 3, 1]
      -> do
        array.sort! do |left, right|
          array.freeze
          left <=> right
        end
      end.should raise_error(FrozenError)

      array.should == [4, 2, 3, 1]
    end

    it 'preserves the receiver when the comparator exits through ensure' do
      array = %w[delta beta alpha charlie]
      calls = 0
      ensured = 0
      result =
        array.sort! do |left, right|
          begin
            GC.start
            calls += 1
            break :stopped if calls == 3
            left <=> right
          ensure
            ensured += 1
          end
        end

      result.should == :stopped
      array.should == %w[delta beta alpha charlie]
      ensured.should == 3
    end
  end

  describe 'Array#sort_by!' do
    it 'caches one key per element in receiver order across garbage collection' do
      array = %w[delta beta alpha charlie]
      seen = []
      result =
        array.sort_by! do |value|
          seen << value
          GC.start
          value.upcase
        end

      result.should equal(array)
      seen.should == %w[delta beta alpha charlie]
      array.should == %w[alpha beta charlie delta]
    end

    it 'visits elements added by the key block' do
      array = [3, 1, 2]
      seen = []
      array.sort_by! do |value|
        seen << value
        array << 4 if value == 3
        -value
      end

      seen.should == [3, 1, 2, 4]
      array.should == [4, 3, 2, 1]
    end
  end

  describe 'Array()' do
    it 'returns an empty array given nil' do
      Array(nil).should == []
    end

    it 'returns the array when given an array' do
      ary = []
      ary.should_not_receive(:to_ary)
      Array(ary).should == []
      Array([1, 2, 3]).should == [1, 2, 3]
    end

    it 'returns an array wrapping other types of items' do
      Array(1).should == [1]
      Array(:foo).should == [:foo]
      Array(/regex/).should == [/regex/]
      o = Object.new
      Array(o).should == [o]
    end

    it 'returns the implicitly converted array if the object responds to to_ary' do
      n = Object.new
      n.should_receive(:to_ary).and_return([3, 4])
      Array(n).should == [3, 4]
      o = mock('thing that responds to to_ary')
      o.should_receive(:to_ary).and_return([10, 20])
      Array(o).should == [10, 20]
    end
  end

  describe '<=>' do
    it 'returns -1, 0, or 1 depending on array elements' do
      ([] <=> []).should == 0
      ([1] <=> []).should == 1
      ([] <=> [1]).should == -1
      ([1] <=> [1]).should == 0
      ([1] <=> [2]).should == -1
      ([2] <=> [1]).should == 1
      ([1, 2] <=> [1]).should == 1
      ([1] <=> [1, 2]).should == -1
      (%w[a b c] <=> %w[a b c]).should == 0
      (%w[a b] <=> %w[a b c]).should == -1
      (%w[a b c] <=> %w[a b]).should == 1
      (%w[a b C] <=> %w[a b c]).should == -1
    end

    it 'returns the first nonzero comparison result unchanged' do
      item = Object.new
      def item.<=>(other)
        225
      end

      ([item] <=> [0]).should == 225
    end

    it 'reads nil when a comparison removes a later element' do
      right = [0, 1]
      item = Object.new
      item.define_singleton_method(:<=>) do |_|
        right.pop
        0
      end

      ([item, 1] <=> right).should be_nil
    end

    it 'compares a recursive receiver against each distinct peer' do
      left = []
      left.push(left, 5)

      (left <=> [[[], 3], 5]).should == 1
    end

    it 'uses the current lengths for a recursive comparison of the same pair' do
      left = []
      right = [0]
      item = Object.new
      inner = nil
      item.define_singleton_method(:<=>) do |_|
        right << 6
        inner = left <=> right
        0
      end
      left << item

      (left <=> right).should == -1
      inner.should == -1
    end

    it 'raises TypeError if #to_ary returns a non-array' do
      x = Object.new
      def x.to_ary
        :sym
      end

      -> { [] <=> x }.should raise_error(TypeError, "can't convert Object to Array (Object#to_ary gives Symbol)")
    end
  end

  describe '#to_a' do
    it 'returns self' do
      a = [1, 2, 3]
      a2 = a.to_a
      a2.object_id.should == a.object_id
      a2.should == a
    end
  end

  describe '#drop_while' do
    it 'propagates an exception from a later block call through ensure' do
      exception = RuntimeError.new('from drop_while')
      caught = nil
      visited = []
      begin
        [1, 2, 3].drop_while do |value|
          begin
            raise exception if value == 2
            true
          ensure
            visited << value
          end
        end
      rescue RuntimeError => error
        caught = error
      end
      caught.should equal(exception)
      visited.should == [1, 2]
    end

    it 'returns the break value from a later block call' do
      result =
        [1, 2, 3].drop_while do |value|
          break :stopped if value == 2
          true
        end
      result.should == :stopped
    end
  end

  describe '#flatten' do
    it 'raises TypeError if #to_ary of an element returns a non-array' do
      x = Object.new
      def x.to_ary
        :sym
      end

      -> { [x].flatten }.should raise_error(TypeError, "can't convert Object to Array (Object#to_ary gives Symbol)")
    end

    it 'keeps elements returning nil from #to_ary' do
      x = Object.new
      def x.to_ary
        nil
      end

      [x].flatten.should == [x]
    end

    it "doesn't try #to_a" do
      x = Object.new
      def x.to_a
        :sym
      end

      [x].flatten.should == [x]
    end

    it 'reads the live prefix and coerces elements from left to right' do
      array = [:old]
      calls = []
      first = Object.new
      second = Object.new
      first.define_singleton_method(:to_ary) do
        calls << :first
        array[0] = :new
        [:nested]
      end
      second.define_singleton_method(:to_ary) do
        calls << :second
        [:last]
      end
      array.push(first, second)

      array.flatten(nil).should == %i[new nested last]
      calls.should == %i[first second]
    end

    it 'uses a traversal stack for deep arrays' do
      array = [1]
      4096.times { array = [array] }

      array.flatten.should == [1]
    end

    it 'allows recursive references beyond the given depth' do
      array = []
      array << array

      array.flatten(1).first.should equal(array)
    end
  end

  describe '#flatten!' do
    it 'keeps the original structure when coercion raises' do
      broken = Object.new
      broken.define_singleton_method(:to_ary) { raise 'from coercion' }
      array = [broken, [1]]

      -> { array.flatten! }.should raise_error(RuntimeError, 'from coercion')
      array.should == [broken, [1]]
    end
  end

  describe 'permutation' do
    it 'returns all non-repeating permutations of the array' do
      a = [1, 2, 3]
      a.permutation.to_a.should == [[1, 2, 3], [1, 3, 2], [2, 1, 3], [2, 3, 1], [3, 1, 2], [3, 2, 1]]
      a.permutation(1).to_a.should == [[1], [2], [3]]
      a.permutation(2).to_a.should == [[1, 2], [1, 3], [2, 1], [2, 3], [3, 1], [3, 2]]
      a.permutation(3).to_a.should == [[1, 2, 3], [1, 3, 2], [2, 1, 3], [2, 3, 1], [3, 1, 2], [3, 2, 1]]
      a.permutation(0).to_a.should == [[]] # one permutation of length 0
      a.permutation(4).to_a.should == [] # no permutations of length 4
      a = ('a'..'e').to_a
      a.permutation(2).to_a.should ==
        [
          %w[a b],
          %w[a c],
          %w[a d],
          %w[a e],
          %w[b a],
          %w[b c],
          %w[b d],
          %w[b e],
          %w[c a],
          %w[c b],
          %w[c d],
          %w[c e],
          %w[d a],
          %w[d b],
          %w[d c],
          %w[d e],
          %w[e a],
          %w[e b],
          %w[e c],
          %w[e d],
        ]
      a.permutation(3).to_a.should ==
        [
          %w[a b c],
          %w[a b d],
          %w[a b e],
          %w[a c b],
          %w[a c d],
          %w[a c e],
          %w[a d b],
          %w[a d c],
          %w[a d e],
          %w[a e b],
          %w[a e c],
          %w[a e d],
          %w[b a c],
          %w[b a d],
          %w[b a e],
          %w[b c a],
          %w[b c d],
          %w[b c e],
          %w[b d a],
          %w[b d c],
          %w[b d e],
          %w[b e a],
          %w[b e c],
          %w[b e d],
          %w[c a b],
          %w[c a d],
          %w[c a e],
          %w[c b a],
          %w[c b d],
          %w[c b e],
          %w[c d a],
          %w[c d b],
          %w[c d e],
          %w[c e a],
          %w[c e b],
          %w[c e d],
          %w[d a b],
          %w[d a c],
          %w[d a e],
          %w[d b a],
          %w[d b c],
          %w[d b e],
          %w[d c a],
          %w[d c b],
          %w[d c e],
          %w[d e a],
          %w[d e b],
          %w[d e c],
          %w[e a b],
          %w[e a c],
          %w[e a d],
          %w[e b a],
          %w[e b c],
          %w[e b d],
          %w[e c a],
          %w[e c b],
          %w[e c d],
          %w[e d a],
          %w[e d b],
          %w[e d c],
        ]
      a.permutation(5).to_a.should ==
        [
          %w[a b c d e],
          %w[a b c e d],
          %w[a b d c e],
          %w[a b d e c],
          %w[a b e c d],
          %w[a b e d c],
          %w[a c b d e],
          %w[a c b e d],
          %w[a c d b e],
          %w[a c d e b],
          %w[a c e b d],
          %w[a c e d b],
          %w[a d b c e],
          %w[a d b e c],
          %w[a d c b e],
          %w[a d c e b],
          %w[a d e b c],
          %w[a d e c b],
          %w[a e b c d],
          %w[a e b d c],
          %w[a e c b d],
          %w[a e c d b],
          %w[a e d b c],
          %w[a e d c b],
          %w[b a c d e],
          %w[b a c e d],
          %w[b a d c e],
          %w[b a d e c],
          %w[b a e c d],
          %w[b a e d c],
          %w[b c a d e],
          %w[b c a e d],
          %w[b c d a e],
          %w[b c d e a],
          %w[b c e a d],
          %w[b c e d a],
          %w[b d a c e],
          %w[b d a e c],
          %w[b d c a e],
          %w[b d c e a],
          %w[b d e a c],
          %w[b d e c a],
          %w[b e a c d],
          %w[b e a d c],
          %w[b e c a d],
          %w[b e c d a],
          %w[b e d a c],
          %w[b e d c a],
          %w[c a b d e],
          %w[c a b e d],
          %w[c a d b e],
          %w[c a d e b],
          %w[c a e b d],
          %w[c a e d b],
          %w[c b a d e],
          %w[c b a e d],
          %w[c b d a e],
          %w[c b d e a],
          %w[c b e a d],
          %w[c b e d a],
          %w[c d a b e],
          %w[c d a e b],
          %w[c d b a e],
          %w[c d b e a],
          %w[c d e a b],
          %w[c d e b a],
          %w[c e a b d],
          %w[c e a d b],
          %w[c e b a d],
          %w[c e b d a],
          %w[c e d a b],
          %w[c e d b a],
          %w[d a b c e],
          %w[d a b e c],
          %w[d a c b e],
          %w[d a c e b],
          %w[d a e b c],
          %w[d a e c b],
          %w[d b a c e],
          %w[d b a e c],
          %w[d b c a e],
          %w[d b c e a],
          %w[d b e a c],
          %w[d b e c a],
          %w[d c a b e],
          %w[d c a e b],
          %w[d c b a e],
          %w[d c b e a],
          %w[d c e a b],
          %w[d c e b a],
          %w[d e a b c],
          %w[d e a c b],
          %w[d e b a c],
          %w[d e b c a],
          %w[d e c a b],
          %w[d e c b a],
          %w[e a b c d],
          %w[e a b d c],
          %w[e a c b d],
          %w[e a c d b],
          %w[e a d b c],
          %w[e a d c b],
          %w[e b a c d],
          %w[e b a d c],
          %w[e b c a d],
          %w[e b c d a],
          %w[e b d a c],
          %w[e b d c a],
          %w[e c a b d],
          %w[e c a d b],
          %w[e c b a d],
          %w[e c b d a],
          %w[e c d a b],
          %w[e c d b a],
          %w[e d a b c],
          %w[e d a c b],
          %w[e d b a c],
          %w[e d b c a],
          %w[e d c a b],
          %w[e d c b a],
        ]
    end
  end

  describe '.[]' do
    it 'returns a new array populated with the given objects' do
      Array[].should == []
      Array.[](1, 'a', /^A/).should == [1, 'a', /^A/]
      Array[2, 'b', /^B/].should == [2, 'b', /^B/]
    end
  end

  describe '.new' do
    it 'returns an empty array given no args' do
      Array.new.should == []
    end

    it 'returns the array when given an array' do
      Array.new([1, 2, 3]).should == [1, 2, 3]
    end

    it 'returns an array of nils given a single integer arg' do
      Array.new(5).should == [nil, nil, nil, nil, nil]
    end

    it 'returns an array filled with the given value and given length' do
      Array.new(5, :foo).should == %i[foo foo foo foo foo]
    end

    it 'handles block correctly' do
      Array.new(2) { |i| i }.should == [0, 1]
    end
  end

  describe 'Array#replace' do
    it 'keeps changes made by a coercion that returns the receiver' do
      array = [1]
      source = Object.new
      source.define_singleton_method(:to_ary) do
        array << 2
        array
      end

      array.replace(source).should equal(array)
      array.should == [1, 2]
    end

    it 'copies the source when coercion freezes the receiver' do
      array = [1, 2, 3]
      contents = [4]
      source = Object.new
      source.define_singleton_method(:to_ary) do
        array.freeze
        contents
      end

      array.replace(source).should equal(array)
      contents << 5
      array.should == [4]
      array.frozen?.should == true
    end
  end

  describe 'Array#initialize' do
    it 'keeps instance variables if called from subclass' do
      foo_class =
        Class.new(Array) do
          attr_reader :foo

          def initialize
            @foo = 1
            super([1])
          end
        end

      foo = foo_class.new
      foo.foo.should == 1
    end

    it 'replaces the contents when reinitializing with a size and default' do
      array = [1, 2, 3]

      array.send(:initialize, 2, :value).should equal(array)
      array.should == %i[value value]
    end

    it 'tries the original object as a size when to_ary returns nil' do
      size = Object.new
      size.define_singleton_method(:to_ary) { nil }
      size.define_singleton_method(:to_int) { 2 }

      Array.new(size).should == [nil, nil]
    end

    it 'keeps the original contents until a block returns and truncates after each store' do
      array = [1, 2, 3]
      snapshots = []
      outcome =
        array.send(:initialize, 3) do |index|
          snapshots << array.dup
          array << :appended
          break :stopped if index == 1
          :written
        end

      initial_contents = updated_mri_arrays ? [] : [1, 2, 3]
      snapshots.should == [initial_contents, [:written]]
      outcome.should == :stopped
      array.should == %i[written appended]
    end

    it 'checks for freezing after converting a size' do
      array = [1, 2, 3]
      size = Object.new
      size.define_singleton_method(:to_int) do
        array.freeze
        2
      end

      -> { array.send(:initialize, size) }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end
  end

  describe '#inspect' do
    it 'returns the syntax representation' do
      [1, 2, 3].inspect.should == '[1, 2, 3]'
    end

    it 'finishes the rendered element when inspection clears the array and suspends' do
      array = []
      item = Object.new
      item.define_singleton_method(:inspect) do
        array.clear
        Fiber.yield(:paused)
        'rendered'
      end
      array.push(item, :removed)
      fiber = Fiber.new { array.inspect }

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == '[rendered]'
    end
  end

  describe '#to_s' do
    it 'returns the syntax representation' do
      [1, 2, 3].to_s.should == '[1, 2, 3]'
    end
  end

  describe '<<' do
    it 'appends an item to the array' do
      a = [1, 2, 3]
      a << 4
      a.should == [1, 2, 3, 4]
    end
  end

  describe '+' do
    it 'returns a new copy of the given arrays' do
      a = [1, 2, 3] + [4, 5, 6]
      a.should == [1, 2, 3, 4, 5, 6]
    end

    it 'uses the current class name when to_ary returns the wrong type' do
      klass =
        Class.new do
          def to_ary
            Object.const_set(:NatalieNamedDuringArrayCoercion, self.class)
            :invalid
          end
        end

      -> { [] + klass.new }.should raise_error(
                   TypeError,
                   "can't convert NatalieNamedDuringArrayCoercion to Array (NatalieNamedDuringArrayCoercion#to_ary gives Symbol)",
                 )
    ensure
      if Object.const_defined?(:NatalieNamedDuringArrayCoercion, false)
        Object.send(:remove_const, :NatalieNamedDuringArrayCoercion)
      end
    end
  end

  describe '-' do
    it 'returns a new copy of the array with elements removed' do
      a = [1, 2, 3, 4, 5, 6] - [1, 4, 5]
      a.should == [2, 3, 6]
      a = [1, 2, 3, 4, 5, 6] - []
      a.should == [1, 2, 3, 4, 5, 6]
    end
  end

  describe '&' do
    it 'should give empty array if either is empty' do
      ([] & []).should == []
      ([1, 2, 3] & []).should == []
      ([] & [1, 2, 3]).should == []
    end

    it 'should give an array with elements in both arrays' do
      ([1, 2, 3] & [1, 2, 3]).should == [1, 2, 3]
      ([1, 2, 3] & [1, 3, 2]).should == [1, 2, 3]
      ([1, 2, 3] & [2, 2, 3, 3, 1]).should == [1, 2, 3]

      ([1] & [2, 2, 3, 3, 1]).should == [1]
      ([3, 2] & [2, 2, 3, 3, 1]).should == [3, 2] # is the order supposed to be fixed?
      ([1, 2, 3] & [4, 5, 6, 7]).should == []
      ([1, 2, 3, -1] & [4, 5, 6, -1, 7]).should == [-1]
    end

    it 'should not modify the original arrays' do
      a = [1, 2, 3]
      b = [2, 4, 6]
      (a & b).should == [2]
      a.should == [1, 2, 3]
      b.should == [2, 4, 6]
    end

    it 'should preserve the order of the left array' do
      ([3, 2, 1] & [1, 2, 3]).should == [3, 2, 1]
      ([2, 1] & [1, 2, 3]).should == [2, 1]
      ([3, 2, 1] & [1, 2]).should == [2, 1]
    end

    it 'should throw on non array argument' do
      -> { [] & -3 }.should raise_error(TypeError, 'no implicit conversion of Integer into Array')
      -> { [] & :foo }.should raise_error(TypeError, 'no implicit conversion of Symbol into Array')
      -> { [] & 'a' }.should raise_error(TypeError, 'no implicit conversion of String into Array')
    end
  end

  describe '#intersection' do
    it 'copies all elements when no arguments are given' do
      a = [1, 2, 1]
      b = a.intersection
      a.should == b
      a.should_not equal(b)
    end

    it 'intersects each operand before coercing the next' do
      first = [1]
      second = Object.new
      second.define_singleton_method(:to_ary) do
        first.replace([2])
        [1, 2]
      end

      [1, 2].intersection(first, second).should == [1]
    end

    it 'looks up and consumes a matching key once in a large intersection' do
      left = Object.new
      right = Object.new
      calls = []
      left.define_singleton_method(:hash) { 42 }
      right.define_singleton_method(:hash) { 42 }
      left.define_singleton_method(:eql?) do |other|
        calls << other
        true
      end

      result = ([left] * 17) & [right]
      result.size.should == 1
      result.first.should equal(left)
      calls.should == [right]
    end

    it 'should give an empty array if any array is empty' do
      [].intersection([1]).should == []
      [1, 2, 3].intersection([1], []).should == []
      [1, 2, 3].intersection([]).should == []
      [1, 2, 3].intersection([1, 2], [], []).should == []
      [1, 2, 3].intersection([], [1, 2], []).should == []
    end

    it 'should throw on non array arguments' do
      -> { [].intersection(-3, :foo) }.should raise_error(TypeError, 'no implicit conversion of Integer into Array')
      -> { [].intersection(:foo, -3) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Array')
      -> { [].intersection('a', -3) }.should raise_error(TypeError, 'no implicit conversion of String into Array')
    end
  end

  describe '#intersect?' do
    it 'coerces the operand before testing whether the receiver is empty' do
      array = []
      operand = Object.new
      operand.define_singleton_method(:to_ary) do
        array << :common
        [:common]
      end

      array.intersect?(operand).should == true
      -> { [].intersect?(:invalid) }.should raise_error(TypeError)
    end
  end

  describe '[]' do
    it 'returns the item at the given index' do
      a = [1, 2, 3, 4, 5, 6]
      a[0].should == 1
      a[1].should == 2
    end

    it 'returns the item offset from the end when given a negative index' do
      a = [1, 2, 3, 4, 5, 6]
      a[-1].should == 6
      a[-2].should == 5
    end

    it 'returns nil when the index is out of range' do
      a = [1, 2, 3, 4, 5, 6]
      a[10].should == nil
      a[-10].should == nil
    end

    it 'returns a sub-array when given a range' do
      a = [1, 2, 3, 4, 5, 6]
      a[0..3].should == [1, 2, 3, 4]
      a[0...3].should == [1, 2, 3]
      a[1..1].should == [2]
      a[1..5].should == [2, 3, 4, 5, 6]
      a[1..6].should == [2, 3, 4, 5, 6]
      a[1..10].should == [2, 3, 4, 5, 6]
      a[6..10].should == []
      a[6..10].should == []
      a[-2..-1].should == [5, 6]
      a[-1..-1].should == [6]
      a[-6..-1].should == [1, 2, 3, 4, 5, 6]
      a[-1..-6].should == []
      a[-10..-9].should == nil
      a[1..-1].should == [2, 3, 4, 5, 6]
      a[1...-1].should == [2, 3, 4, 5]
      a[1...1].should == []
      a[-1...-1].should == []
      a = []
      a[0..-2].should == []
    end

    it 'should return nil when given range starting after length of array' do
      a = [1, 2, 3]
      a[4..5].should == nil
      a[4..3].should == nil
      a[4..2].should == nil
      a[4..-1].should == nil
      a[-10..-1].should == nil

      b = []
      b[0..100].should == []
      b[-0..100].should == []
      b[1..100].should == nil
      b[-1..100].should == nil
    end

    it 'should throw an error on unknown argument types' do
      a = [1, 2, 3]
      -> { a['a'] }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a['a', 'b'] }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a['a'..'c'] }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a[:foo] }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[:foo, :bar] }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[:foo..:bar] }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[[]] }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a[[1]] }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a[nil] }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[1, nil] }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
    end
  end

  describe '[]=' do
    it 'snapshots a self replacement before growing and shifting the receiver' do
      array = Array.new(40) { |index| index }
      original = array.dup
      array[2, 2] = array
      array.should == [0, 1] + original + original.drop(4)
    end

    it 'stores the original replacement as a scalar if to_ary returns nil' do
      array = [1, 2, 3]
      value = Object.new
      value.define_singleton_method(:to_ary) { nil }
      array[1, 1] = value
      array[1].should equal(value)
    end

    it 'resolves numeric and range starts at the appropriate stage of replacement coercion' do
      array = [1, 2, 3, 4]
      value = Object.new
      value.define_singleton_method(:to_ary) do
        array.replace([5, 6, 7])
        [8]
      end

      array[-2, 1] = value
      array.should == [5, 8, 7]
      array.replace([1, 2, 3, 4])
      array[-2..-2] = value
      array.should == [5, 6, 8]
    end

    it 'checks whether replacement coercion froze the receiver' do
      array = [1, 2, 3]
      value = Object.new
      value.define_singleton_method(:to_ary) do
        array.freeze
        [4]
      end

      -> { array[1, 1] = value }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end

    it 'resolves range bounds against the length before coercing the endpoints' do
      array = [1, 2, 3, 4]
      first = Object.new
      last = Object.new
      first.define_singleton_method(:<=>) { |_| 0 }
      first.define_singleton_method(:to_int) do
        array.pop
        -2
      end
      last.define_singleton_method(:to_int) do
        array.pop
        -1
      end

      array[Range.new(first, last)] = [8]
      array.should == [1, 2, 8]
    end

    it 'rejects an index that cannot fit in the buffer' do
      array = [1, 2, 3]
      -> { array[9_223_372_036_854_775_807] = 4 }.should raise_error(IndexError)
      array.should == [1, 2, 3]
    end

    context 'given a single number argument' do
      it 'replaces the item at the given index' do
        a = [1, 2, 3, 4, 5, 6]
        a[1] = 'two'
        a.should == [1, 'two', 3, 4, 5, 6]
      end

      it 'fills the array with nils when the index is larger than array' do
        a = [1, 2, 3, 4, 5, 6]
        a[10] = 11
        a.should == [1, 2, 3, 4, 5, 6, nil, nil, nil, nil, 11]
      end

      it 'should start from the back for a negative number' do
        a = [1, 2, 3]
        a[-1] = 11
        a.should == [1, 2, 11]
      end

      it 'should raise an error if negative index before beginning' do
        a = [1, 2, 3]
        -> { a[-4] = :foo }.should raise_error(IndexError, 'index -4 too small for array; minimum: -3')
        -> { a[-100] = :foo }.should raise_error(IndexError, 'index -100 too small for array; minimum: -3')
      end

      it 'should extend and put nil' do
        a = [1, 2, 3]
        a[4] = nil
        a.should == [1, 2, 3, nil, nil]

        a[0] = nil
        a.should == [nil, 2, 3, nil, nil]
      end

      it 'should not all items of an array as rhs but as array' do
        a = [1, 2, 3]
        a[1] = [9, 10]
        a.should == [1, [9, 10], 3]
      end
    end

    context 'given two number arguments' do
      it 'should replace the item at the start position and remove all the ones after' do
        a = [1, 2, 3]
        (a[0, 2] = 'a').should == 'a'
        a.should == ['a', 3]
      end

      it 'should insert a new item for length = 0' do
        a = [1, 2, 3]
        (a[1, 0] = 'x').should == 'x'
        a.should == [1, 'x', 2, 3]
      end

      it 'should not extend the array if start + size beyond array size' do
        a = [1, 2, 3]
        a[2, 6] = 99
        a.should == [1, 2, 99]
      end

      it 'should start from the back given a negative start' do
        a = [1, 2, 3]
        a[-2, 6] = 99
        a.should == [1, 99]
        a[-2, 0] = 101
        a.should == [101, 1, 99]
      end

      it 'should extend and put nil' do
        a = [1, 2, 3]
        a[4, 2] = nil
        a.should == [1, 2, 3, nil, nil]

        a[0, 2] = nil
        a.should == [nil, 3, nil, nil]
      end

      it 'should add all items of an separately for rhs array' do
        a = [1, 2, 3]
        a[1, 2] = [9, 10]
        a.should == [1, 9, 10]

        a = [1, 2, 3, 4]
        a[1, 1] = [11, 12]
        a.should == [1, 11, 12, 3, 4]
      end

      it 'should raise an error on negative length' do
        a = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
        -> { a[-2, -1] = 99 }.should raise_error(IndexError, 'negative length (-1)')
        -> { a[-2, -3] = 99 }.should raise_error(IndexError, 'negative length (-3)')
        -> { a[0, -4] = 99 }.should raise_error(IndexError, 'negative length (-4)')
        -> { a[100, -5] = 99 }.should raise_error(IndexError, 'negative length (-5)')
        -> { a[1, -6] = 99 }.should raise_error(IndexError, 'negative length (-6)')
      end
    end

    context 'given a range' do
      it 'should remove all items in range and add value add start of range' do
        a = [1, 2, 3]
        a[2..3] = :foo
        a.should == [1, 2, :foo]

        a[1..1] = 'a'
        a.should == [1, 'a', :foo]
      end

      it 'should only insert element if start and end are size of array' do
        a = []
        a[0...0] = 1
        a.should == [1]
        a[1...1] = '2'
        a.should == [1, '2']

        a[1...1] = :onepointfive
        a.should == [1, :onepointfive, '2']
      end

      it 'should replace items if not excluding end and within array size' do
        a = [1, 2, 3]
        a[1..1] = :nottwo
        a.should == [1, :nottwo, 3]
      end

      it 'should insert items when range is excluding end and start and end the same' do
        a = [1, 2, 3]
        a[1...1] = '1.5'
        a.should == [1, '1.5', 2, 3]
        a[-1...-1] = '2.5'
        a.should == [1, '1.5', 2, '2.5', 3]
      end

      it 'should not extend the array past the original size even if end is larger' do
        a = [1, 2, 3]
        a[2..100] = 4
        a.should == [1, 2, 4]
      end

      it 'should only extend the array until start and not end of range' do
        a = [1, 2, 3]
        a[5..100] = 'x'
        a.should == [1, 2, 3, nil, nil, 'x']
      end

      it 'should replace only the items at negative start when range ends with negative' do
        a = [1, 2, 3]
        a[-1..-5] = 4
        a.should == [1, 2, 4, 3]
      end

      it 'should replace the items if range goes from negative to positive' do
        a = [1, 2, 3]
        a[-2..3] = :foo
        a.should == [1, :foo]

        # end before start (after conversion)
        a = [1, 2, 3, 4]
        a[-2..1] = :foo
        a.should == [1, 2, :foo, 3, 4]
      end

      it 'should add all items of an separately for rhs array' do
        a = [1, 2, 3]
        a[1..2] = [9, 10]
        a.should == [1, 9, 10]

        a = [1, 2, 3, 4]
        a[1..1] = [11, 12]
        a.should == [1, 11, 12, 3, 4]
      end

      it 'should?' do
        a = [1, 2, 3]
        -> { a[-4..-6] = 3 }.should raise_error(RangeError, '-4..-6 out of range')
        -> { a[-4..0] = 3 }.should raise_error(RangeError, '-4..0 out of range')
        -> { a[-4..2] = 3 }.should raise_error(RangeError, '-4..2 out of range')
        -> { a[-4...-6] = 3 }.should raise_error(RangeError, '-4...-6 out of range')
        -> { a[-4...0] = 3 }.should raise_error(RangeError, '-4...0 out of range')
        -> { a[-4...2] = 3 }.should raise_error(RangeError, '-4...2 out of range')

        -> { a[-100...100] = 3 }.should raise_error(RangeError, '-100...100 out of range')
      end
    end

    it 'should throw an error on unknown argument types' do
      a = [1, 2, 3]
      -> { a['a'] = 1 }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a['a', 'b'] = 'd' }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a['a'..'c'] = :a }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a[:foo] = 'v' }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[:foo, :bar] = 'id' }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[:foo..:bar] = 0 }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[:foo...:bar] = 't' }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a[[]] = [1, 2] }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a[[1]] = [3, 4] }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')

      -> { a[nil] = [3, 4] }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[nil] = nil }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[nil, nil] = nil }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[3, nil] = nil }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[nil, 3] = nil }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[nil, nil] = 'a' }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[3, nil] = :foo }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a[nil, 3] = -5 }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
    end
  end

  describe '#size' do
    it 'returns the array size' do
      [].size.should == 0
      [1, 2, 3, 4, 5, 6].size.should == 6
    end
  end

  describe '#length' do
    it 'returns the array size' do
      [].length.should == 0
      [1, 2, 3, 4, 5, 6].length.should == 6
    end
  end

  describe '#any?' do
    context 'given no args' do
      it 'returns true if the array has any items' do
        [].any?.should == false
        [1, 2, 3, 4, 5, 6].any?.should == true
      end
    end

    context 'given block' do
      it 'should use the condition of the block' do
        [1, 2, 3].any? { |i| i == 2 }.should == true
        [1, 2, 3].any? { |i| i == 4 }.should == false
      end
    end
  end

  describe '==' do
    it 'returns true if the two arrays are equal' do
      ([] == [1]).should == false
      ([] == []).should == true
      ([1, 2, 3] == [1, 2, 3]).should == true
      ([1, 2, 3] == [3, 2, 1]).should == false
    end

    it 'does not return true always for recursive arrays' do
      a = []
      a << a
      a.should_not == [[2]]
    end

    it 'rechecks the lengths after an element comparison mutates the peer' do
      right = [0, 1]
      item = Object.new
      item.define_singleton_method(:==) do |_|
        right.clear
        true
      end

      ([item, 1] == right).should == false
    end

    it 'runs eql? on a pair already being compared by ==' do
      right = [0]
      item = Object.new
      left = [item]
      item.define_singleton_method(:==) { |_| left.eql?(right) }
      item.define_singleton_method(:eql?) { |_| false }

      (left == right).should == false
    end

    it 'compares the same pair independently while another fiber is suspended' do
      item = Object.new
      left = [item]
      right = [0]
      comparison_fiber = Fiber.new { left == right }
      item.define_singleton_method(:==) do |_|
        if Fiber.current == comparison_fiber
          Fiber.yield(:paused)
          true
        else
          false
        end
      end
      comparison_fiber.resume.should == :paused
      (left == right).should == false
      comparison_fiber.resume.should == true
    end

    it 'clears the active pair when an element comparison exits with throw' do
      item = Object.new
      should_throw = true
      item.define_singleton_method(:==) do |_|
        throw :exit, :thrown if should_throw
        false
      end
      left = [item]
      right = [0]

      catch(:exit) { left == right }.should == :thrown
      should_throw = false
      (left == right).should == false
    end
  end

  describe 'eql?' do
    it 'does not return true always for recursive arrays' do
      a = []
      a << a
      a.should_not eql [[2]]
    end

    it 'treats a nil element comparison result as false' do
      item = Object.new
      def item.eql?(other)
        nil
      end

      [item].eql?([0]).should == false
    end
  end

  describe '#each' do
    it 'evaluates the block for each item in the array' do
      result = []
      [1, 2, 3].each { |i| result << i * 2 }
      result.should == [2, 4, 6]
    end
  end

  describe '#each_with_index' do
    it 'evaluates the block for each item in the array, passing along an index too' do
      result = []
      %w[a b c].each_with_index { |c, i| result << [c, i] }
      result.should == [['a', 0], ['b', 1], ['c', 2]]
    end

    it 'returns an enumerator' do
      enum = %w[a b c].each_with_index
      enum.should be_an_instance_of(Enumerator)
      enum.to_a.should == [['a', 0], ['b', 1], ['c', 2]]
    end
  end

  describe '#map' do
    it 'returns a new array of the result of evaluating the block for each item in the array' do
      result = [1, 2, 3].map { |i| i * 2 }
      result.should == [2, 4, 6]
    end

    it 'keeps earlier results alive while a later block call collects garbage' do
      result =
        [1, 2, 3].map do |value|
          GC.start
          String.new(value.to_s)
        end
      result.should == %w[1 2 3]
    end

    it 'keeps a block argument frame across fiber suspension and nested calls' do
      count = ->(*arguments) { arguments.size }
      many = Array.new(150, :argument)
      fiber =
        Fiber.new do
          [String.new('held')].map do |value|
            Fiber.yield(:paused)
            [value, count.call(*many)]
          end
        end

      fiber.resume.should == :paused
      [1, 2].map { |value| value + 1 }.should == [2, 3]
      GC.start
      fiber.resume.should == [['held', 150]]
    end

    it 'propagates a later block exception through ensure' do
      error = RuntimeError.new('from map')
      caught = nil
      visited = []
      begin
        [1, 2, 3].map do |value|
          begin
            raise error if value == 2
            value * 2
          ensure
            visited << value
          end
        end
      rescue RuntimeError => exception
        caught = exception
      end
      caught.should equal(error)
      visited.should == [1, 2]
    end
  end

  describe '#collect' do
    it 'returns a new array of the result of evaluating the block for each item in the array' do
      result = [1, 2, 3].collect { |i| i * 2 }
      result.should == [2, 4, 6]
    end
  end

  describe '#minmax' do
    it 'preserves both comparator arguments across a nested call and collection' do
      count_args = ->(*arguments) { arguments.size }
      arguments = Array.new(150, :argument)
      values = %w[c a b].map { |value| String.new(value) }

      result =
        values.minmax do |*pair|
          pair.size.should == 2
          values.should include(pair[0], pair[1])
          count_args.call(*arguments).should == 150
          GC.start
          pair[0] <=> pair[1]
        end
      result.should == %w[a c]
    end

    it 'includes elements appended by the comparator' do
      array = [3, 1, 2]
      result =
        array.minmax do |left, right|
          array << 10 if array.size == 3
          left <=> right
        end
      result.should == [1, 10]
    end
  end

  describe '#first' do
    it 'returns the first item in the array' do
      [1, 2, 3].first.should == 1
    end

    it 'returns nil if the array is empty' do
      [].first.should == nil
    end
  end

  describe '#last' do
    it 'returns the last item in the array' do
      [1, 2, 3].last.should == 3
    end

    it 'returns nil if the array is empty' do
      [].last.should == nil
    end
  end

  describe '#first(n)' do
    it 'should return a new array of the first n elements' do
      [1, 2, 3].first(1).should == [1]
      [1, 2, 3].first(2).should == [1, 2]
      [1, 2, 3].first(3).should == [1, 2, 3]
      %w[a b].first(1).should == ['a']
    end

    it 'returns an empty array if n == 0' do
      [1, 2, 3].first(0).should == []
      [].first(0).should == []
    end

    it 'returns empty array if the array is empty' do
      [].first(2).should == []
    end

    it 'Should raise ArgumentError on negative n' do
      -> { [].first(-1) }.should raise_error(ArgumentError, 'negative array size')
    end
  end

  describe '#last(n)' do
    it 'should return a new array of the last n elements' do
      [1, 2, 3].last(1).should == [3]
      [1, 2, 3].last(2).should == [2, 3]
      [1, 2, 3].last(3).should == [1, 2, 3]
      %w[a b].last(1).should == ['b']
    end

    it 'returns an empty array if n <= 0' do
      [1, 2, 3].last(0).should == []
      [].last(0).should == []
    end

    it 'returns empty array if the array is empty' do
      [].last(2).should == []
    end

    it 'Should raise ArgumentError on negative n' do
      -> { [].last(-1) }.should raise_error(ArgumentError, 'negative array size')
    end
  end

  describe '#drop(n)' do
    it 'should return the same array for drop 0' do
      a = []
      a.drop(0).should == []
      a.should == []

      a = [1, 2, 3]
      a.drop(0).should == [1, 2, 3]
      a.should == [1, 2, 3]
    end

    it 'should throw error on negative index' do
      -> { [].drop(-1) }.should raise_error(ArgumentError, 'attempt to drop negative size')
      -> { [1, 2, 3].drop(-2) }.should raise_error(ArgumentError, 'attempt to drop negative size')
    end

    it 'should return the array with the first n elements removed' do
      a = [1, 2, 3]
      a.drop(1).should == [2, 3]
      a.drop(2).should == [3]
      a.drop(3).should == []
      a.should == [1, 2, 3]
    end

    it 'should not throw if dropping more items than array size' do
      a = [1, 2, 3]
      a.drop(4).should == []
      a.drop(5).should == []
      a.drop(1000).should == []
      a.should == [1, 2, 3]
    end
  end

  describe '#to_ary' do
    it 'returns itself' do
      [1, 2, 3].to_ary.should == [1, 2, 3]
    end
  end

  describe '#pop' do
    it 'uses the initial frozen check when coercing a count' do
      array = [1, 2, 3]
      count = Object.new
      count.define_singleton_method(:to_int) do
        array.freeze
        2
      end

      if updated_mri_arrays
        -> { array.pop(count) }.should raise_error(FrozenError)
        array.should == [1, 2, 3]
      else
        array.pop(count).should == [2, 3]
        array.should == [1]
      end
    end

    it 'removes the last item and returns it' do
      a = [1, 2, 3]
      a.pop.should == 3
      a.should == [1, 2]
    end

    it 'returns nil if the array is empty' do
      a = []
      a.pop.should == nil
      a.should == []
    end
  end

  describe '#include?' do
    it 'matches an identical object before dispatching equality' do
      object = Object.new
      object.define_singleton_method(:==) { |_| raise 'dispatched equality for an identical object' }
      array = [object]

      array.include?(object).should == true
      array.index(object).should == 0
      array.rindex(object).should == 0
    end

    it 'returns true if the given item is present in the array' do
      [1, 2, 3].include?(3).should == true
      [1, 2, 3].include?(4).should == false
      [].include?(4).should == false
    end
  end

  describe '#sort' do
    it 'returns a sorted copy of the array' do
      a = [5, 3, 2, 1, 7, 9]
      a2 = a.sort
      a2.should == [1, 2, 3, 5, 7, 9]
      a.should == [5, 3, 2, 1, 7, 9]
      %w[a z c foo bar].sort.should == %w[a bar c foo z]
    end
  end

  describe '#product' do
    it 'retains converted operands while the next conversion suspends' do
      first = Object.new
      first.define_singleton_method(:to_ary) { [String.new('first')] }
      second = Object.new
      second.define_singleton_method(:to_ary) do
        Fiber.yield(:paused)
        [String.new('second')]
      end

      fiber = Fiber.new { [0, 1].product(first, second) }
      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == [[0, 'first', 'second'], [1, 'first', 'second']]
    end

    it 'retains the remaining rows while its block runs garbage collection' do
      array = [1, 2, 3].freeze
      rows = []
      result =
        array.product([4, 5]) do |row|
          GC.start
          rows << row
        end

      result.should equal(array)
      rows.should == [[1, 4], [1, 5], [2, 4], [2, 5], [3, 4], [3, 5]]
    end
  end

  describe '#join' do
    it 'returns an empty string for an empty array' do
      [].join(',').should == ''
    end

    it 'returns the only element in a 1-element array' do
      ['foo'].join(',').should == 'foo'
      [1].join(',').should == '1'
    end

    ruby_version_is ''...'3.4' do
      it 'returns the items joined together in a string' do
        %w[foo bar].join('').should == 'foobar'
        %w[foo bar].join(',').should == 'foo,bar'
        [:foo, 2, nil, 'bar', { baz: :buz }].join(',').should == 'foo,2,,bar,{:baz=>:buz}'
      end
    end

    ruby_version_is '3.4' do
      it 'returns the items joined together in a string' do
        %w[foo bar].join('').should == 'foobar'
        %w[foo bar].join(',').should == 'foo,bar'
        [:foo, 2, nil, 'bar', { baz: :buz }].join(',').should == 'foo,2,,bar,{baz: :buz}'
      end
    end

    it 'does not mutate anything' do
      a = %w[foo bar]
      a.join(' ')
      a.should == %w[foo bar]
    end

    it 'keeps two joins of the same array independent while conversion suspends' do
      item = Object.new
      item.define_singleton_method(:to_ary) do
        Fiber.yield(:paused)
        [String.new('converted')]
      end
      array = [String.new('held'), item]
      first = Fiber.new { array.join(':') }
      second = Fiber.new { array.join(',') }

      first.resume.should == :paused
      second.resume.should == :paused
      GC.start
      first.resume.should == 'held:converted'
      second.resume.should == 'held,converted'
    end
  end

  describe '#select' do
    it 'retains selected heap values while later callbacks run GC' do
      result =
        [nil, String.new('keep'), false, String.new('also keep')].select do |value|
          GC.start
          value
        end
      result.should == ['keep', 'also keep']
    end

    it 'returns a new array containing items for which the block yielded true' do
      [1, 2, 3, 4].select { |i| i % 2 == 0 }.should == [2, 4]
    end

    it 'returns an enumerator when no block is given' do
      e = [1, 2, 3, 4].select
      e.should be_an_instance_of(Enumerator)
      e.each { |i| i <= 2 }.should == [1, 2]
    end
  end

  describe '#reject' do
    it 'propagates a block break after filtering has started' do
      visited = []
      result =
        [1, 2, 3].reject do |value|
          break :finished if value == 2

          false
        ensure
          visited << value
        end
      result.should == :finished
      visited.should == [1, 2]
    end

    it 'returns a new array containing items for which the block yielded false' do
      [1, 2, 3, 4].reject { |i| i % 2 == 0 }.should == [1, 3]
    end

    it 'returns an enumerator when no block is given' do
      e = [1, 2, 3, 4].reject
      e.should be_an_instance_of(Enumerator)
      e.each { |i| i <= 2 }.should == [3, 4]
    end
  end

  describe '#shift' do
    it 'checks whether count coercion froze the receiver before removing elements' do
      array = [1, 2, 3]
      count = Object.new
      count.define_singleton_method(:to_int) do
        array.freeze
        2
      end

      -> { array.shift(count) }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end

    it 'works' do
      a = [1, 2, 3, 4, 5]
      a.shift.should == 1
      a.shift(2).should == [2, 3]
      a.shift(0).should == []
      a.should == [4, 5]
    end
  end

  describe '#sample' do
    it 'works' do
      a = [1, 2, 3]

      occurrences = []

      1000.times do
        sample = a.sample

        occurrences << sample unless occurrences.include?(sample)
      end

      a.each { |e| occurrences.include?(e).should == true }
    end

    it 'returns nil for empty arrays' do
      [].sample.should == nil
    end
  end

  describe '#max' do
    specify do
      [].max.should == nil
      [10].max.should == 10
      [1, 3].max.should == 3
      [1, 0, -1].max.should == 1
      %w[abc mno xyz].max.should == 'xyz'
    end
  end

  describe '#min' do
    specify do
      [].min.should == nil
      [10].min.should == 10
      [1, 3].min.should == 1
      [1, 0, -1].min.should == -1
      %w[abc mno xyz].min.should == 'abc'
    end
  end

  describe 'counted Array extrema' do
    it 'returns an Array and validates the count on an empty receiver' do
      [].min(2).should == []
      [].max(2).should == []
      -> { [].min(-1) }.should raise_error(ArgumentError)
      -> { [].max(-1) }.should raise_error(ArgumentError)
    end

    it 'keeps the original candidates across GC when a comparison clears the receiver' do
      array = %w[held a later].map { |item| String.new(item) }
      fiber =
        Fiber.new do
          array.max(2) do |left, right|
            unless array.empty?
              array.clear
              Fiber.yield(:paused)
            end
            left <=> right
          end
        end

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == %w[later held]
    end
  end

  describe '#clear' do
    it 'should leave an empty array empty' do
      a = []
      a.clear.should equal(a)
      a.should == []
    end

    it 'should clear a non empty array' do
      a = [1, 2, 'bar']
      a.clear.should equal(a)
      a.should == []
    end
  end

  describe '#at' do
    it 'requires an integer index even when given a range' do
      -> { [1, 2, 3].at(0..1) }.should raise_error(TypeError)
    end

    it 'should return the item at the given index' do
      a = [:foo, 'bar', 2]
      a.at(0).should == :foo
      a.at(1).should == 'bar'
      a.at(2).should == 2
    end

    it 'negative index should give elements from the back' do
      a = [1, 2, 3]
      a.at(-1).should == 3
      a.at(-2).should == 2
      a.at(-3).should == 1
    end

    it 'should return nil on index out of bounds' do
      a = [0]
      a.at(1).should == nil
      a.at(2).should == nil
      a.at(-2).should == nil
      a = []
      a.at(0).should == nil
      a.at(-1).should == nil
    end
  end

  describe '#fetch' do
    it 'warns about a superseded default even when the index is present' do
      result = nil
      -> { result = [42].fetch(0, :default) { :block } }.should complain(/block supersedes default value argument/)
      result.should == 42
    end

    it 'looks up the index against the receiver after coercion' do
      array = [1, 2, 3]
      index = Object.new
      index.define_singleton_method(:to_int) do
        array << 4
        -1
      end

      array.fetch(index).should == 4
    end
  end

  describe '#fetch_values' do
    it 'keeps its partial result and reads later indexes after a fallback mutates the receiver' do
      array = [String.new('held')]
      index = Object.new
      index.define_singleton_method(:to_int) { 8 }
      count = ->(*arguments) { arguments.size }
      many = Array.new(150, :argument)
      fiber =
        Fiber.new do
          array.fetch_values(0, index, -1) do |missing|
            missing.should equal(index)
            array.replace([:replacement])
            Fiber.yield(:paused)
            count.call(*many)
          end
        end

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == ['held', 150, :replacement]
    end
  end

  describe '#assoc' do
    it 'should return nil on empty array' do
      a = []
      a.assoc(0).should == nil
    end

    it 'should return nil on array without array with matching first element' do
      a = [1, 2, [3, 4], [5, 6]]
      a.assoc(0).should == nil
      a.assoc(1).should == nil
      a.assoc(4).should == nil
    end

    it 'should return the array matching the first element' do
      a = [[1]]
      a.assoc(1).should == [1]
    end

    it 'should return the first array with matching first element' do
      a = [[2, 1], [1, 2], [2, 1, 3], [1, 3]]
      a.assoc(1).should == [1, 2]
      a.assoc(2).should == [2, 1]
    end

    it 'skips a nil conversion and visits rows appended during conversion' do
      row = [1, 2]
      item = Object.new
      rows = [item]
      item.define_singleton_method(:to_ary) do
        rows << row
        nil
      end

      rows.assoc(1).should equal(row)
    end
  end

  describe '#rassoc' do
    it 'should return nil on empty array' do
      a = []
      a.rassoc(0).should == nil
    end

    it 'should return nil on array without array with matching first element' do
      a = [1, 2, [3, 4], [5, 6]]
      a.rassoc(0).should == nil
      a.rassoc(1).should == nil
      a.rassoc(3).should == nil
    end

    it 'should return the array matching the first element' do
      a = [[2, 1]]
      a.rassoc(1).should == [2, 1]
    end

    it 'should return the first array with matching first element' do
      a = [[2, 1], [1, 2], [2, 1, 3], [1, 2, 3]]
      a.rassoc(1).should == [2, 1]
      a.rassoc(2).should == [1, 2]
    end

    it 'checks rows appended by the key comparison' do
      row = [1, 2]
      key = Object.new
      rows = [[0, key]]
      key.define_singleton_method(:==) do |_|
        rows << row
        false
      end

      rows.rassoc(2).should equal(row)
    end

    it 'matches an identical key without calling its equality method' do
      key = Object.new
      key.define_singleton_method(:==) { |_| raise 'unexpected comparison' }
      row = [1, key]

      [row].rassoc(key).should equal(row)
    end
  end

  describe '#compact' do
    specify do
      [].compact.should == []
      [nil, 1, nil].compact.should == [1]
      [nil, false].compact.should == [false]
      a = []
      a.compact.object_id.should_not == a.object_id
    end
  end

  describe '#insert' do
    it 'coerces the index even when there are no values to insert' do
      array = [1, 2, 3]
      -> { array.insert(Object.new) }.should raise_error(TypeError)
      array.should == [1, 2, 3]
    end

    it 'uses the current length and arguments after index coercion' do
      array = [1, 2, 3]
      index = Object.new
      arguments = Array.new(150) { |i| i }
      count = ->(*values) { values.size }
      index.define_singleton_method(:to_int) do
        count.call(*arguments).should == 150
        array.pop
        -1
      end

      array.insert(index, :first, :second).should equal(array)
      array.should == [1, 2, :first, :second]
    end

    it 'checks whether coercion froze the receiver' do
      array = [1, 2, 3]
      index = Object.new
      index.define_singleton_method(:to_int) do
        array.freeze
        0
      end

      -> { array.insert(index, :value) }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end

    it 'rejects indices beyond the signed bounds of the buffer' do
      array = [1, 2, 3]
      -> { array.insert(-9_223_372_036_854_775_808, :value) }.should raise_error(
                   IndexError,
                   'index -9223372036854775808 too small for array; minimum: -4',
                 )
      -> { array.insert(9_223_372_036_854_775_807, :value) }.should raise_error(
                   IndexError,
                   'index 9223372036854775807 too big',
                 )
      array.should == [1, 2, 3]
    end
  end

  describe '#delete' do
    it 'calls == from left to right and returns the last matching object' do
      calls = []
      first = Object.new
      survivor = Object.new
      last = Object.new
      first.define_singleton_method(:==) do |_|
        calls << :first
        true
      end
      survivor.define_singleton_method(:==) do |_|
        calls << :survivor
        false
      end
      last.define_singleton_method(:==) do |_|
        calls << :last
        true
      end
      last.define_singleton_method(:!=) { |_| raise 'unexpected comparison' }
      array = [first, survivor, last]

      array.delete(:target).should equal(last)
      calls.should == %i[first survivor last]
      array.size.should == 1
      array.first.should equal(survivor)
    end

    it 'passes the missing target to the fallback block' do
      [1].delete(:target) { |target| target }.should == :target
    end

    it 'does not call the fallback block when it deletes nil' do
      array = [nil, 1, nil]
      array.delete(nil) { raise 'unexpected fallback' }.should be_nil
      array.should == [1]
    end

    it 'keeps earlier moves and the unread tail when a comparison raises' do
      survivor = Object.new
      interrupt = Object.new
      interrupt.define_singleton_method(:==) { |_| raise 'comparison failed' }
      array = [:target, survivor, interrupt]

      -> { array.delete(:target) }.should raise_error(RuntimeError, 'comparison failed')
      array.size.should == 3
      array[0].should equal(survivor)
      array[1].should equal(survivor)
      array[2].should equal(interrupt)
    end
  end

  describe '#delete_at' do
    it 'returns nil for an out-of-bounds index on a frozen array' do
      array = [1, 2, 3].freeze
      array.delete_at(5).should == nil
      array.should == [1, 2, 3]
    end
  end

  describe '#push' do
    specify do
      a = []
      a.push
      a.should == []
      a.push(1, 2, 3)
      a.should == [1, 2, 3]
      a.push(4)
      a.should == [1, 2, 3, 4]
    end
  end

  describe '#pack' do
    describe 'c' do
      it 'handles bignums' do
        %w[c C].each do |directive|
          [0xdef0_abcd_3412_7856].pack(directive).should == 'V'.b
          [fixnum_max + 1].pack(directive).should == "\x00".b
          [fixnum_max + 2].pack(directive).should == "\x01".b
          [-fixnum_max - 1].pack(directive).should == "\x00".b
          [-fixnum_max - 2].pack(directive).should == "\xFF".b

          -> { [0xdef0_abcd_3412_7856].pack(directive + '>') }.should raise_error(
                       ArgumentError,
                       "'>' allowed only after types sSiIlLqQjJ",
                     )
          -> { [0xdef0_abcd_3412_7856].pack(directive + '<') }.should raise_error(
                       ArgumentError,
                       "'<' allowed only after types sSiIlLqQjJ",
                     )
        end
      end
    end

    describe 'i' do
      it 'handles bignums' do
        %w[i I].each do |directive|
          [0xdef0_abcd_3412_7856].pack(directive).should == "Vx\x124".b
          [fixnum_max + 1].pack(directive).should == "\x00\x00\x00\x00".b
          [fixnum_max + 2].pack(directive).should == "\x01\x00\x00\x00".b
          [-fixnum_max - 1].pack(directive).should == "\x00\x00\x00\x00".b
          [-fixnum_max - 2].pack(directive).should == "\xFF\xFF\xFF\xFF".b

          little_endian do
            [0xdef0_abcd_3412_7856].pack(directive + '>').should == "4\x12xV".b
            [0xdef0_abcd_3412_7856].pack(directive + '<').should == "Vx\x124".b
          end
        end
      end
    end

    describe 'j' do
      it 'handles bignums' do
        %w[j J].each do |directive|
          [0xdef0_abcd_3412_7856].pack(directive).should == "Vx\x124\xCD\xAB\xF0\xDE".b
          [fixnum_max + 1].pack(directive).should == "\x00\x00\x00\x00\x00\x00\x00@".b
          [fixnum_max + 2].pack(directive).should == "\x01\x00\x00\x00\x00\x00\x00@".b
          [-fixnum_max - 1].pack(directive).should == "\x00\x00\x00\x00\x00\x00\x00\xC0".b
          [-fixnum_max - 2].pack(directive).should == "\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xBF".b

          little_endian do
            [0xdef0_abcd_3412_7856].pack(directive + '>').should == "\xDE\xF0\xAB\xCD4\x12xV".b
            [0xdef0_abcd_3412_7856].pack(directive + '<').should == "Vx\x124\xCD\xAB\xF0\xDE".b
          end
        end
      end
    end

    describe 'l' do
      it 'handles bignums' do
        %w[l L].each do |directive|
          [0xdef0_abcd_3412_7856].pack(directive).should == "Vx\x124".b
          [fixnum_max + 1].pack(directive).should == "\x00\x00\x00\x00".b
          [fixnum_max + 2].pack(directive).should == "\x01\x00\x00\x00".b
          [-fixnum_max - 1].pack(directive).should == "\x00\x00\x00\x00".b
          [-fixnum_max - 2].pack(directive).should == "\xFF\xFF\xFF\xFF".b

          little_endian do
            [0xdef0_abcd_3412_7856].pack(directive + '>').should == "4\x12xV".b
            [0xdef0_abcd_3412_7856].pack(directive + '<').should == "Vx\x124".b
          end
        end
      end
    end

    describe 's' do
      it 'handles bignums' do
        %w[s S].each do |directive|
          [0xdef0_abcd_3412_7856].pack(directive).should == 'Vx'.b
          [fixnum_max + 1].pack(directive).should == "\x00\x00".b
          [fixnum_max + 2].pack(directive).should == "\x01\x00".b
          [-fixnum_max - 1].pack(directive).should == "\x00\x00".b
          [-fixnum_max - 2].pack(directive).should == "\xFF\xFF".b

          little_endian do
            [0xdef0_abcd_3412_7856].pack(directive + '>').should == 'xV'.b
            [0xdef0_abcd_3412_7856].pack(directive + '<').should == 'Vx'.b
          end
        end
      end
    end
  end

  describe '#append' do
    specify do
      a = []
      a.append
      a.should == []
      a.append(1, 2, 3)
      a.should == [1, 2, 3]
      a.append(4)
      a.should == [1, 2, 3, 4]
    end
  end

  describe '#index' do
    it 'checks elements appended by an equality callback' do
      first = Object.new
      array = [first]
      first.define_singleton_method(:==) do |_|
        array << :target
        false
      end

      array.index(:target).should == 1
      array.size.should == 2
      array.first.should equal(first)
    end

    specify do
      a = [1, 2, 3]
      a.index(2).should == 1
      a = %w[a b c]
      a.index('c').should == 2
      a.index('d').should == nil
      a.index(nil).should == nil
      a.index { |i| i == 'a' }.should == 0
      # TODO
      #a.index.should be_an_instance_of(Enumerator)
      #a.index.each { |i| i == 'c' }.should == 2
    end

    it 'should return the first occurrence of object' do
      a = [1, 2, 2, 3, 4, 1]
      a.index(1).should == 0
      a.index(2).should == 1
      a.index { |i| i == 3 or i == 4 }.should == 3
    end
  end

  describe '#find_index' do
    specify do
      a = [1, 2, 3]
      a.find_index(2).should == 1
      a = %w[a b c]
      a.find_index('c').should == 2
      a.find_index('d').should == nil
      a.find_index(nil).should == nil
      a.find_index { |i| i == 'a' }.should == 0
      # TODO
      #a.find_index.should be_an_instance_of(Enumerator)
      #a.find_index.each { |i| i == 'c' }.should == 2
    end

    it 'should return the first occurrence of object' do
      a = [1, 2, 2, 3, 4, 1]
      a.find_index(1).should == 0
      a.find_index(2).should == 1
      a.find_index { |i| i == 3 or i == 4 }.should == 3
    end
  end

  describe '#uniq' do
    specify do
      [1, 1, 2, 1, 3, 3, 1.0].uniq.should == [1, 2, 3, 1.0]
      %w[a b b a].uniq.should == %w[a b]
      o1 = Object.new
      o2 = Object.new
      [o1, o1, o2].uniq.should == [o1, o2]
    end

    it 'does not call the block for a singleton' do
      [1].uniq { raise 'unexpected yield' }.should == [1]
      [1].uniq! { raise 'unexpected yield' }.should be_nil
    end

    it 'visits elements appended by the key block' do
      array = [1, 1]
      seen = []
      result =
        array.uniq do |value|
          seen << value
          array << 2 if seen.size == 1
          value
        end

      result.should == [1, 2]
      seen.should == [1, 1, 2]
    end

    it 'does not hash or compare a colliding key again when adding it' do
      first = Object.new
      second = Object.new
      calls = []
      first.define_singleton_method(:hash) do
        calls << :first_hash
        42
      end
      second.define_singleton_method(:hash) do
        calls << :second_hash
        42
      end
      second.define_singleton_method(:eql?) do |_|
        calls << :second_eql
        false
      end

      [first, second].uniq.size.should == 2
      calls.should == %i[first_hash second_hash second_eql]
    end
  end

  describe '#uniq!' do
    it 'preserves the receiver class and instance variables' do
      subclass = Class.new(Array)
      array = subclass[1, 1]
      array.instance_variable_set(:@saved, :value)

      array.uniq!.should equal(array)
      array.class.should equal(subclass)
      array.instance_variable_get(:@saved).should == :value
      array.should == [1]
    end

    it 'checks whether key generation froze the receiver before replacing it' do
      array = [1, 1]
      -> do
        array.uniq! do |value|
          array.freeze
          value
        end
      end.should raise_error(FrozenError)
      array.should == [1, 1]
    end
  end

  describe '#reverse' do
    it 'should give the same array for empty or single element' do
      [].reverse.should == []
      [1].reverse.should == [1]
      [:foo].reverse.should == [:foo]
    end

    it 'should swap the elements for arrays of size 2' do
      [1, 2].reverse.should == [2, 1]
      [2, 1].reverse.should == [1, 2]
    end

    it 'should reverse the entire array' do
      [1, 2, 3].reverse.should == [3, 2, 1]
      [1, 2, 3, 4].reverse.should == [4, 3, 2, 1]
      [1, 2, 3, 4, 5].reverse.should == [5, 4, 3, 2, 1]
    end

    it 'should not reverse the original array' do
      a = [1, 2, 3]
      a.reverse.should == [3, 2, 1]
      a.should == [1, 2, 3]
    end
  end

  describe '#reverse!' do
    it 'should give the same array for empty and singleton array' do
      a = []
      a.reverse!.should equal(a)
      a = [1]
      a.reverse!.should equal(a)
      a.should == [1]
    end

    it 'should reverse the array in place' do
      a = [1, 2, 3]
      a.reverse!.should equal(a)
      a.should == [3, 2, 1]

      a = [1, 2, 3, 4]
      a.reverse!.should equal(a)
      a.should == [4, 3, 2, 1]
    end
  end

  describe '#concat' do
    it 'leaves the receiver intact if a later operand cannot be converted' do
      array = [1, 2]
      -> { array.concat([3, 4], Object.new) }.should raise_error(TypeError)
      array.should == [1, 2]
    end

    it 'copies the original receiver when a later operand converts to it' do
      array = [1, 2]
      operand = Object.new
      operand.define_singleton_method(:to_ary) do
        GC.start
        array
      end

      array.concat([3, 4], operand).should equal(array)
      array.should == [1, 2, 3, 4, 1, 2]
    end

    it 'should give itself even with no arguments' do
      a = [1, 2, 3]
      b = a.concat
      a.should equal(b)
      b.should == [1, 2, 3]
    end

    it 'should give itself and not a copy when concatenating' do
      a = [1, 2]
      a.concat([3, 4]).should equal(a)
      a.should == [1, 2, 3, 4]
    end

    it 'should give the concatonation of two arrays' do
      [1, 2].concat([3, 4]).should == [1, 2, 3, 4]
      [].concat([1, 2]).should == [1, 2]
      [3, 4].concat([]).should == [3, 4]
    end

    it 'should concatenate all the arrays' do
      [1].concat([999], [3, 4], [5, [6, 7]]).should == [1, 999, 3, 4, 5, [6, 7]]
      [:foo].concat([:bar], [3], ['c']).should == [:foo, :bar, 3, 'c']
    end

    it 'should raise error on non array argument' do
      -> { [1].concat([2], 3) }.should raise_error(TypeError, 'no implicit conversion of Integer into Array')
      -> { [1].concat([2], :foo) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Array')
      -> { [1].concat([2], 'a') }.should raise_error(TypeError, 'no implicit conversion of String into Array')
    end
  end

  describe '#rindex' do
    it 'stops if an equality callback removes the next index' do
      last = Object.new
      array = [0, 1, 2, 3, last]
      last.define_singleton_method(:==) do |_|
        array.pop(3)
        false
      end

      array.rindex(1).should == nil
      array.should == [0, 1]
    end

    it 'checks the new last unvisited index when the block shrinks the receiver' do
      array = [0, 1, 2, 3, 4, 5]
      seen = []
      result =
        array.rindex do |value|
          seen << value
          array.pop(4) if value == 5
          value == 1
        end

      result.should == 1
      seen.should == [5, 1]
    end

    specify do
      a = [1, 2, 3]
      a.rindex(2).should == 1
      a = %w[a b c]
      a.rindex('c').should == 2
      a.rindex('d').should == nil
      a.rindex(nil).should == nil
      a.rindex { |i| i == 'a' }.should == 0
      # TODO
      #a.index.should be_an_instance_of(Enumerator)
      #a.index.each { |i| i == 'c' }.should == 2
    end

    it 'should return the first occurrence of object' do
      a = [1, 2, 2, 3, 4, 1]
      a.rindex(1).should == 5
      a.rindex(2).should == 2
      a.rindex { |i| i == 3 or i == 4 }.should == 4
    end
  end

  describe '#none?' do
    it 'returns true if the array has no items' do
      [].none?.should == true
    end

    it 'returns true if the array has only falsy items' do
      [nil, false].none?.should == true
    end

    it 'returns false if any item is truthy' do
      [1].none?.should == false
      [:foo].none?.should == false
      [[]].none?.should == false
      ['c'].none?.should == false
    end

    it 'should support block based condition' do
      [1, 2, 3].none? { |i| i == 2 }.should == false
      [1, 2, 3].none? { |i| i == 4 }.should == true
    end
  end

  describe '#one?' do
    it 'returns false if the array has no items' do
      [].one?.should == false
    end

    it 'returns false if the array has only falsy items' do
      [nil, false].one?.should == false
      [nil].one?.should == false
      [nil, false, nil, false, nil, false].one?.should == false
    end

    it 'returns true if the array has exactly one item which is truthy' do
      [1].one?.should == true
      [1, 2].one?.should == false

      [:foo].one?.should == true
      %i[foo baar].one?.should == false

      [[]].one?.should == true
      [[], []].one?.should == false

      ['c'].one?.should == true
      %w[c z].one?.should == false
    end

    it 'should support block based condition' do
      [1, 2, 3].one? { |i| i == 2 }.should == true
      [1, 2, 3].one? { |i| i >= 2 }.should == false
    end
  end

  describe '#difference' do
    it 'keeps values that are == but have different eql? identities' do
      ([1, 1, 2] - [1.0, 2]).should == [1, 1]
      [1, 1, 2].difference([1.0], [2]).should == [1, 1]
    end

    it 'coerces the operands before scanning the receiver' do
      receiver = [1, 2]
      first = [1]
      second = Object.new
      second.define_singleton_method(:to_ary) do
        receiver << 3
        first.replace([2])
        [3]
      end

      receiver.difference(first, second).should == [1]
    end

    it 're-reads the receiver slot after a hash lookup in binary subtraction' do
      exclusions = [0] * 17
      receiver = [1] * 17
      item = Object.new
      item.define_singleton_method(:hash) do
        receiver[0] = :replacement
        42
      end
      receiver[0] = item

      (receiver - exclusions).first.should == :replacement
      receiver[0] = item
      receiver.difference(exclusions).first.should equal(item)
    end
  end

  describe '#union' do
    it 'removes duplicates when called without arguments' do
      [1, 1, 2, 1.0].union.should == [1, 2, 1.0]
    end

    it 'coerces every operand before collecting values' do
      receiver = [:receiver]
      contents = [:before]
      first = Object.new
      second = Object.new
      first.define_singleton_method(:to_ary) { contents }
      second.define_singleton_method(:to_ary) do
        receiver << :added
        contents.replace([:after])
        [:last]
      end

      receiver.union(first, second).should == %i[receiver added after last]
    end

    it 'should give a copy of self when no arguments given' do
      a = [1, 2, 3]
      b = a.union
      a.should == b
      a.should_not equal(b)
    end

    it 'should give empty array only if both empty' do
      [].union([]).should == []
      [].union([], []).should == []
      [].union([], [], []).should == []
    end

    it 'should give an array with elements in either arrays' do
      [1, 2].union([3, 4]).should == [1, 2, 3, 4]
      [].union([1, 2, 3]).should == [1, 2, 3]
      [3, 1, 2].union([]).should == [3, 1, 2]

      [].union([], [1], [1], [1, 2], [], [2]).should == [1, 2]
    end

    it 'should preserve order' do
      [1, 2].union([3, 4]).should == [1, 2, 3, 4]
      [3, 4].union([1, 2]).should == [3, 4, 1, 2]
      [0].union([1], [2], [3]).should == [0, 1, 2, 3]

      [0].union([2], [1], [1], [1, 2], [], [2]).should == [0, 2, 1]
    end

    it 'should throw on non array arguments' do
      -> { [].union(-3, :foo) }.should raise_error(TypeError, 'no implicit conversion of Integer into Array')
      -> { [].union(:foo, -3) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Array')
      -> { [].union('a', -3) }.should raise_error(TypeError, 'no implicit conversion of String into Array')
    end
  end

  describe '#|' do
    it 'uses the incoming value as the receiver of eql? for small inputs' do
      first = Object.new
      second = Object.new
      second.define_singleton_method(:eql?) { |other| other.equal?(first) }
      second.define_singleton_method(:hash) { raise 'unexpected hash' }

      ([first] | [second]).should == [first]
    end

    it 'should give empty array only if both empty' do
      ([] | []).should == []
    end

    it 'should give an array with elements in either array' do
      ([1, 2] | [3, 4]).should == [1, 2, 3, 4]
      ([] | [1, 2, 3]).should == [1, 2, 3]
      ([3, 1, 2] | []).should == [3, 1, 2]
    end

    it 'should not duplicate elements' do
      ([1, 1, 1, 1, 1, 1, 1] | [2, 2, 2, 2, 2, 2, 1, 2]).should == [1, 2]
      ([:foo, 'bar', 3] | [:foo, 'bar', 3, :foo, 'bar', 3, :foo, 'bar', 3]).should == [:foo, 'bar', 3]
    end

    it 'should not modify the original array' do
      a = [1, 2]
      b = [2, 4]
      (a | b).should == [1, 2, 4]
      a.should == [1, 2]
      b.should == [2, 4]
    end

    it 'should preserve order' do
      ([1, 2] | [3, 4]).should == [1, 2, 3, 4]
      ([3, 4] | [1, 2]).should == [3, 4, 1, 2]
    end

    it 'should throw on non array argument' do
      -> { [] | -3 }.should raise_error(TypeError, 'no implicit conversion of Integer into Array')
      -> { [] | :foo }.should raise_error(TypeError, 'no implicit conversion of Symbol into Array')
      -> { [] | 'a' }.should raise_error(TypeError, 'no implicit conversion of String into Array')
    end
  end

  describe '#rotate' do
    it 'copies the receiver after coercing the count' do
      array = [1, 2, 3]
      count = Object.new
      count.define_singleton_method(:to_int) do
        array << 4
        1
      end

      array.rotate(count).should == [2, 3, 4, 1]
      array.should == [1, 2, 3, 4]
    end

    context 'given no arguments' do
      it 'should return an new empty array when called on empty' do
        [].rotate.should == []

        a = []
        a.rotate.should_not equal(a)
      end

      it 'should not modify the original array' do
        a = [1, 2]
        b = a.rotate
        a.should == [1, 2]
        b.should == [2, 1]
      end

      it 'should rotate the array' do
        [1].rotate.should == [1]
        [1, 2].rotate.should == [2, 1]
        [1, :foo, 'bar', 4].rotate.should == [:foo, 'bar', 4, 1]
      end
    end

    context 'given an argument' do
      it 'should return a copy of the original array when count = 0' do
        a = [1, 2, 3]
        b = a.rotate(0)
        b.should_not equal(a)
        b.should == a
      end

      it 'should rotate the array count amount of times' do
        [1, 2, 3].rotate(2).should == [3, 1, 2]
        [:foo, 'bar', 3, 2].rotate(2).should == [3, 2, :foo, 'bar']
      end

      it 'should handle larger than or equal to size rotations' do
        [1, 2, 3].rotate(3).should == [1, 2, 3]
        [1, 2, 3].rotate(4).should == [2, 3, 1]
        [1, 2, 3].rotate(5).should == [3, 1, 2]
        [1, 2, 3].rotate(3000).should == [1, 2, 3]
        [1, 2, 3].rotate(3001).should == [2, 3, 1]
      end

      it 'should handle negative numbers as right rotations' do
        [1, 2, 3].rotate(-0).should == [1, 2, 3]
        [1, 2, 3].rotate(-1).should == [3, 1, 2]
        [1, 2, 3].rotate(-2).should == [2, 3, 1]
        [1, 2, 3].rotate(-3).should == [1, 2, 3]
        [1, 2, 3].rotate(-4).should == [3, 1, 2]
      end

      it 'should return a copy even with negative count' do
        a = [1, 2, 3]
        b = a.rotate(-2)
        b.should_not equal(a)
        b.should == [2, 3, 1]
        a.should == [1, 2, 3]
      end

      it 'should raise an error if non number argument' do
        -> { [].rotate(:foo) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
        -> { [].rotate([]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
        -> { [].rotate('a') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      end
    end
  end

  describe '#rotate!' do
    it 'rotates by the smallest signed 64-bit count' do
      array = [1, 2, 3, 4, 5]
      array.rotate!(-9_223_372_036_854_775_808).should equal(array)
      array.should == [3, 4, 5, 1, 2]
    end

    it 'checks for freezing after coercing the count' do
      array = [1, 2, 3]
      count = Object.new
      count.define_singleton_method(:to_int) do
        array.freeze
        1
      end

      -> { array.rotate!(count) }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end

    context 'given no arguments' do
      it 'should return itself even when called on empty' do
        a = []
        a.rotate!.should equal(a)
        a.should == []
      end

      it 'should modify the original array' do
        a = [1, 2]
        b = a.rotate!
        a.should == [2, 1]
        b.should equal(a)
      end

      it 'should rotate the array' do
        [1].rotate!.should == [1]
        [1, 2].rotate!.should == [2, 1]
        [1, :foo, 'bar', 4].rotate!.should == [:foo, 'bar', 4, 1]
      end
    end

    context 'given an argument' do
      it 'should return the original array when count = 0' do
        a = [1, 2, 3]
        b = a.rotate!(0)
        b.should equal(a)
        a.should == [1, 2, 3]
      end

      it 'should rotate the array count amount of times' do
        [1, 2, 3].rotate!(2).should == [3, 1, 2]
        [:foo, 'bar', 3, 2].rotate!(2).should == [3, 2, :foo, 'bar']
      end

      it 'should handle larger than or equal to size rotations' do
        [1, 2, 3].rotate!(3).should == [1, 2, 3]
        [1, 2, 3].rotate!(4).should == [2, 3, 1]
        [1, 2, 3].rotate!(5).should == [3, 1, 2]
        [1, 2, 3].rotate!(3000).should == [1, 2, 3]
        [1, 2, 3].rotate!(3001).should == [2, 3, 1]
      end

      it 'should handle negative numbers as right rotations' do
        [1, 2, 3].rotate!(-0).should == [1, 2, 3]
        [1, 2, 3].rotate!(-1).should == [3, 1, 2]
        [1, 2, 3].rotate!(-2).should == [2, 3, 1]
        [1, 2, 3].rotate!(-3).should == [1, 2, 3]
        [1, 2, 3].rotate!(-4).should == [3, 1, 2]
      end

      it 'should modify self even with negative count' do
        a = [1, 2, 3]
        a.rotate!(-2).should equal(a)
        a.should == [2, 3, 1]
      end

      it 'should raise an error if non number argument' do
        -> { [].rotate!(:foo) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
        -> { [].rotate!([]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
        -> { [].rotate!('a') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      end
    end
  end

  describe '#slice' do
    it 'uses the receiver after the start argument is coerced' do
      array = [1, 2, 3]
      start = Object.new
      start.define_singleton_method(:to_int) do
        array.clear
        array << :new
        0
      end

      array.slice(start, 2).should == [:new]
      array.should == [:new]
    end

    it 'returns the item at the given index' do
      a = [1, 2, 3, 4, 5, 6]
      a.slice(0).should == 1
      a.slice(1).should == 2
    end

    it 'returns the item offset from the end when given a negative index' do
      a = [1, 2, 3, 4, 5, 6]
      a.slice(-1).should == 6
      a.slice(-2).should == 5
    end

    it 'returns nil when the index is out of range' do
      a = [1, 2, 3, 4, 5, 6]
      a.slice(10).should == nil
      a.slice(-10).should == nil
    end

    it 'returns a sub-array when given a range' do
      a = [1, 2, 3, 4, 5, 6]
      a.slice(0..3).should == [1, 2, 3, 4]
      a.slice(0...3).should == [1, 2, 3]
      a.slice(1..1).should == [2]
      a.slice(1..5).should == [2, 3, 4, 5, 6]
      a.slice(1..6).should == [2, 3, 4, 5, 6]
      a.slice(1..10).should == [2, 3, 4, 5, 6]
      a.slice(6..10).should == []
      a.slice(6..10).should == []
      a.slice(-2..-1).should == [5, 6]
      a.slice(-1..-1).should == [6]
      a.slice(-6..-1).should == [1, 2, 3, 4, 5, 6]
      a.slice(-1..-6).should == []
      a.slice(-10..-9).should == nil
      a.slice(1..-1).should == [2, 3, 4, 5, 6]
      a.slice(1...-1).should == [2, 3, 4, 5]
      a.slice(1...1).should == []
      a.slice(-1...-1).should == []
      a = []
      a.slice(0..-2).should == []
    end

    it 'should return nil when given range starting after length of array' do
      a = [1, 2, 3]
      a.slice(4..5).should == nil
      a.slice(4..3).should == nil
      a.slice(4..2).should == nil
      a.slice(4..-1).should == nil
      a.slice(-10..-1).should == nil

      b = []
      b.slice(0..100).should == []
      b.slice(-0..100).should == []
      b.slice(1..100).should == nil
      b.slice(-1..100).should == nil
    end

    it 'should throw an error on unknown argument types' do
      a = [1, 2, 3]
      -> { a.slice('a') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice('a', 'b') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice('a'..'c') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice(:foo) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice(:foo, :bar) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice(:foo..:bar) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice([]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a.slice([1]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a.slice(nil) }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a.slice(1, nil) }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
    end

    it 'raises a RangeError if passed a range with a bound that is too large' do
      array = [1, 2, 3, 4, 5, 6]
      -> { array.slice(bignum_value..(bignum_value + 1)) }.should raise_error(RangeError)
      -> { array.slice(0..bignum_value) }.should raise_error(RangeError)
    end
  end

  describe '#slice!' do
    it 'raises before removing elements when the requested endpoint overflows' do
      array = [1, 2, 3]
      -> { array.slice!(1, 9_223_372_036_854_775_807) }.should raise_error(ArgumentError, 'array size too big')
      array.should == [1, 2, 3]
    end

    it 'checks whether the start argument froze the receiver' do
      array = [1, 2, 3]
      start = Object.new
      start.define_singleton_method(:to_int) do
        array.freeze
        0
      end

      -> { array.slice!(start, 2) }.should raise_error(FrozenError)
      array.should == [1, 2, 3]
    end

    context 'given one integer argument' do
      it 'should give nil for out of range elements' do
        a = []
        a.slice!(1).should == nil
        a.should == []

        a.slice!(-1).should == nil
        a.should == []

        a = [1]
        a.slice!(2).should == nil
        a.should == [1]

        a.slice!(-2).should == nil
        a.should == [1]
      end

      it 'should remove and return the element at the index' do
        a = [1, 2, 3]
        a.slice!(0).should == 1
        a.should == [2, 3]

        a.slice!(1).should == 3
        a.should == [2]
      end
    end

    context 'given two number arguments' do
      it 'should give nil for start value out of range' do
        a = []
        a.slice!(1, 10).should == nil
        a.slice!(1, 2).should == nil
        a.slice!(1, 3).should == nil
        a.slice!(1, 0).should == nil
        a.should == []

        a.slice!(-1, 1).should == nil
        a.slice!(-1, 0).should == nil
        a.slice!(-1, 2).should == nil
        a.should == []

        a = [1]
        a.slice!(2, 1).should == nil
        a.slice!(2, 2).should == nil
        a.slice!(2, 10).should == nil
        a.slice!(2, 0).should == nil
        a.should == [1]

        a.slice!(-2, 5).should == nil
        a.slice!(-2, 3).should == nil
        a.slice!(-2, 1).should == nil
        a.slice!(-2, 0).should == nil
        a.should == [1]
      end

      it 'should return nil for negative lengths' do
        a = [1, 2]

        a.slice!(0, -1).should == nil
        a.slice!(2, -1).should == nil
        a.slice!(1, -1).should == nil
        a.slice!(-1, -1).should == nil
        a.slice!(-2, -1).should == nil

        a.slice!(0, -1).should == nil
        a.slice!(2, -10).should == nil
        a.slice!(1, -12).should == nil
      end

      it 'should remove `length` elements from `start` always as array' do
        a = [1, 2, 3]
        a.slice!(1, 2).should == [2, 3]
        a.should == [1]

        a = [1, 2, 3]
        a.slice!(1, 1).should == [2]
        a.should == [1, 3]

        a = [1, 2, 3]
        a.slice!(0, 5).should == [1, 2, 3]
        a.should == []

        a = [1, 2, 3]
        a.slice!(2, 5).should == [3]
        a.should == [1, 2]

        a = [1, 2, 3]
        a.slice!(0, 0).should == []
        a.slice!(1, 0).should == []
        a.slice!(2, 0).should == []
        a.should == [1, 2, 3]
      end
    end

    context 'given a range' do
      it 'should return nil for start out of range' do
        a = []
        a.slice!(1..1).should == nil
        a.slice!(1...1).should == nil
        a.slice!(1..2).should == nil
        a.slice!(1..-1).should == nil
        a.slice!(-1..2).should == nil
        a.should == []

        a.slice!(-1..1).should == nil
        a.slice!(-1..0).should == nil
        a.slice!(-1..2).should == nil
        a.should == []

        a = [1]
        a.slice!(2..1).should == nil
        a.slice!(2..2).should == nil
        a.slice!(2..10).should == nil
        a.slice!(2..0).should == nil
        a.should == [1]

        a.slice!(-2..5).should == nil
        a.slice!(-2..3).should == nil
        a.slice!(-2..1).should == nil
        a.slice!(-2..0).should == nil
        a.should == [1]
      end

      it 'should remove and return the items at the indices from the range' do
        a = [1, 2, 3]
        a.slice!(1..2).should == [2, 3]
        a.should == [1]

        a = [1, 2, 3]
        a.slice!(1...2).should == [2]
        a.should == [1, 3]

        a = [1, 2, 3]
        a.slice!(1..1).should == [2]
        a.should == [1, 3]

        a = [1, 2, 3]
        a.slice!(1...1).should == []
        a.should == [1, 2, 3]

        a = [1, 2, 3]
        a.slice!(0..5).should == [1, 2, 3]
        a.should == []

        a = [1, 2, 3]
        a.slice!(2..5).should == [3]
        a.should == [1, 2]
      end
    end

    it 'should throw an error on unknown argument types' do
      a = [1, 2, 3]
      -> { a.slice!('a') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice!('a', 'b') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice!('a'..'c') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
      -> { a.slice!(:foo) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice!(:foo, :bar) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice!(:foo..:bar) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      -> { a.slice!([]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a.slice!([1]) }.should raise_error(TypeError, 'no implicit conversion of Array into Integer')
      -> { a.slice!(nil) }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { a.slice!(1, nil) }.should raise_error(TypeError, 'no implicit conversion from nil to integer')

      -> { a.slice!(1..2, nil) }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
      -> { a.slice!(1..2, []) }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
      -> { a.slice!(1..2, 'a') }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
      -> { a.slice!(1..2, :foo) }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
      -> { a.slice!(1..2, [[1, 2]]) }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
      -> { a.slice!(1..2, 3..4) }.should raise_error(TypeError, 'no implicit conversion of Range into Integer')
    end
  end

  describe '#hash' do
    it 'does not return the same hash for two different arrays' do
      [1, 1].hash.should_not == [2, 2].hash
      [[1, 2], [3, 2]].hash.should_not == [[1, 3], [2, 3]].hash
    end

    it 'does not collide when array contains duplicate elements' do
      found_hashes = []
      (0..100).each do |length|
        current_hash = (0..length).to_a.map { |x| 0 }.hash
        found_hashes.find_index(current_hash).should be_nil
        found_hashes << current_hash
      end
    end

    slow_test do
      it 'has a collision rate lower or equal to MRI' do
        # MRI Collision rate for this test suite is 0.11428571428571429%, rounded up to 0.115
        found_hashes = {}
        collisions = {}
        numeric_literals = (0..9).to_a
        string_literals = %w[r u b y MRI ruby]
        bool_literals = [true, false]
        floating_points = numeric_literals.map { |i| i / 2.2 }
        literals = numeric_literals + string_literals + bool_literals + floating_points
        (0..4).each do |length|
          literals.repeated_combination(length) do |combo|
            current_hash = combo.hash
            found_collision_combo = found_hashes[current_hash]
            if found_collision_combo
              next if found_collision_combo.eql? current_hash
              collisions[current_hash] = combo
            else
              found_hashes[current_hash] = combo
            end
          end
        end

        collisions_count = collisions.size
        total_count = found_hashes.size + collisions_count
        collision_rate = 1.0 * collisions_count / total_count
        if collision_rate > 0.115
          raise SpecFailedException,
                "collision rate is #{collision_rate} which is higher than MRI's collision rate of 0.115"
        end
      end
    end
  end

  describe '#fill' do
    it 'fills an inclusive zero endpoint and extends to a zero-width start' do
      [1].fill(:value, 0..0).should == [:value]
      [1].fill(:value, 4, 0).should == [1, nil, nil, nil]
    end

    it 'stops when the block removes the current index' do
      array = [0, 1, 2, 3]
      seen = []
      result =
        array.fill do |index|
          seen << index
          array.pop(3) if index == 1
          :value
        end

      result.should equal(array)
      array.should == [:value]
      seen.should == [0, 1]
    end

    it 'coerces the start before checking whether the receiver is frozen' do
      index = Object.new
      index.define_singleton_method(:to_int) { raise 'conversion failed' }

      -> { [1].freeze.fill(:value, index) }.should raise_error(RuntimeError, 'conversion failed')
    end

    it 'finishes a fill when the block freezes its receiver' do
      array = [0, 0]
      fill = -> do
        array.fill do |index|
          array.freeze
          index
        end
      end
      if updated_mri_arrays
        fill.should raise_error(FrozenError)
        array.should == [0, 0]
      else
        fill.call.should == [0, 1]
      end
    end
  end

  describe '#values_at' do
    it 'includes in-range negative starts and continues after empty ranges' do
      [1, 2, 3].values_at(-2..-1, 2..1, 0).should == [2, 3, 1]
    end

    it 'appends before later conversions and normalizes ranges against the original length' do
      array = %i[first second third]
      index = Object.new
      index.define_singleton_method(:to_int) do
        array[0] = :changed
        array.pop
        -1
      end

      array.values_at(0, index, -2..-1, 1).should == [:first, :second, :second, nil, :second]
    end

    it 'accepts range-like operands' do
      operand = Object.new
      operand.define_singleton_method(:begin) { 1 }
      operand.define_singleton_method(:end) { 3 }
      operand.define_singleton_method(:exclude_end?) { true }

      [1, 2, 3, 4].values_at(operand).should == [2, 3]
    end

    it 'raises for a padded result beyond the maximum array size' do
      -> { [0].values_at(0...(2**63 - 1)) }.should raise_error(IndexError)
    end
  end

  describe '#bsearch' do
    it 'should match last element' do
      [0, 1, 2, 3, 4].bsearch { |x| x == 4 }.should == 4
    end

    it 'does not fail on empty array' do
      [].bsearch { true }.should == nil
    end

    it 'yields nil for indices removed while its block is running' do
      %i[bsearch bsearch_index].each do |method|
        array = [0, 1, 2, 3]
        probes = []
        result =
          array.public_send(method) do |value|
            probes << value
            array.clear
            !value.nil?
          end

        probes.should == [2, nil]
        result.should == (method == :bsearch ? nil : 2)
      end
    end

    it 'uses the sign of a Numeric result compared with zero' do
      match = Rational(0, 1)
      [1].bsearch { match }.should == 1
      -> { [1].bsearch { Float::NAN } }.should raise_error(ArgumentError, 'comparison of Float with 0 failed')
      -> { [1].bsearch { Complex(1, 2) } }.should raise_error(ArgumentError, 'comparison of Complex with 0 failed')
    end
  end

  describe '#*' do
    it 'tries the integer conversion if to_str returns nil' do
      factor = Object.new
      factor.define_singleton_method(:to_str) { nil }
      factor.define_singleton_method(:to_int) { 2 }
      ([1, 2] * factor).should == [1, 2, 1, 2]
    end

    it 'checks the result size before allocating' do
      count = 9_223_372_036_854_775_807
      ([] * count).should == []
      -> { [1, 2, 3] * count }.should raise_error(ArgumentError, 'argument too big')
    end

    it 'returns a new array with self repeated n times' do
      expected = []
      100.times { expected.push(1, 2, 3) }
      ([1, 2, 3] * 100).should == expected
    end
  end

  describe '#replace' do
    it 'does nothing if called with self' do
      a = %i[foo bar]
      id_was = a.object_id
      a.replace(a).should == %i[foo bar]
      a.object_id.should == id_was
    end
  end
end

describe 'Array search offsets' do
  it 'keeps the offset when the search is deferred' do
    array = [1, 2, 3, 1, 2, 3]
    array.index.each { |item| item == 1 }.should == 0
    ruby_version_is '4.1' do
      array.index(offset: 2).each { |item| item == 1 }.should == 3
      array.rindex(offset: -3).each { |item| item == 2 }.should == 1
      -> { array.index(1, offset: nil) }.should raise_error(TypeError)
    end
  end
end
