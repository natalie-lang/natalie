require_relative '../spec_helper'

class Foo
  def initialize(x)
    @x = x
    @y = 2
  end

  attr_accessor :x
end

describe 'instance variables' do
  it 'preserves copied entries through resizing, removal, and collection' do
    object = Object.new
    names = 80.times.map { |index| :"@value_#{index}" }
    names.each_with_index { |name, index| object.instance_variable_set(name, String.new("value-#{index}")) }
    object.instance_variable_set(:@nil_value, nil)
    object.instance_variable_set(:@false_value, false)

    copy = object.dup
    copy.instance_variables.should == object.instance_variables
    names.drop(8).each { |name| object.remove_instance_variable(name) }
    object.instance_variable_set(names[2], 'updated')

    GC.start
    object.instance_variables.sort.should == (names.take(8) + %i[@nil_value @false_value]).sort
    object.instance_variable_get(names[2]).should == 'updated'
    names.each_with_index { |name, index| copy.instance_variable_get(name).should == "value-#{index}" }
    copy.instance_variable_defined?(:@nil_value).should == true
    copy.remove_instance_variable(:@nil_value).should == nil
    copy.instance_variable_defined?(:@nil_value).should == false
    copy.remove_instance_variable(:@false_value).should == false
  end

  it 'can store new instance variables after removing the last entry' do
    [1, 24].each do |count|
      object = Object.new
      names = count.times.map { |index| :"@entry_#{index}" }
      names.each { |name| object.instance_variable_set(name, name) }
      names.each { |name| object.remove_instance_variable(name).should == name }
      object.instance_variables.should == []

      GC.start
      object.instance_variable_set(:@replacement, 'new')
      object.instance_variables.should == [:@replacement]
      object.instance_variable_get(:@replacement).should == 'new'
    end
  end

  it 'keeps values aligned when objects with the same ivars diverge' do
    first = Foo.new(String.new('first'))
    second = Foo.new(String.new('second'))
    first.instance_variable_set(:@extra, String.new('extra'))
    first.remove_instance_variable(:@x).should == 'first'
    first.x = String.new('replacement')
    duplicate = first.dup
    duplicate.x = String.new('duplicate')

    GC.start
    first.x.should == 'replacement'
    first.instance_variable_get(:@y).should == 2
    first.instance_variable_get(:@extra).should == 'extra'
    second.x.should == 'second'
    second.instance_variable_defined?(:@extra).should == false
    duplicate.x.should == 'duplicate'
    duplicate.instance_variable_get(:@extra).should == 'extra'
    first.instance_variables.sort.should == %i[@extra @x @y]
  end

  it 'reads the same ivar site across different layouts' do
    klass =
      Class.new do
        def read
          @cached_value
        end
      end
    front = klass.new
    front.instance_variable_set(:@cached_value, :front)
    back = klass.new
    back.instance_variable_set(:@first, :other)
    back.instance_variable_set(:@cached_value, :back)
    large = klass.new
    large.instance_variable_set(:@cached_value, :large)
    17.times { |index| large.instance_variable_set(:"@padding_#{index}", index) }

    3.times { [front, back, large, klass.new].map(&:read).should == [:front, :back, :large, nil] }
    front.remove_instance_variable(:@cached_value)
    front.read.should == nil
    back.read.should == :back
  end

  it 'keeps cached reads consistent while another thread changes the ivar layout' do
    klass =
      Class.new do
        attr_reader :answer

        def read
          @answer
        end
      end
    object = klass.new
    object.instance_variable_set(:@first, :other)
    object.instance_variable_set(:@answer, :correct)
    stable = object.dup
    writer =
      Thread.new do
        100.times do
          object.remove_instance_variable(:@first)
          object.instance_variable_set(:@first, :other)
          Thread.pass
        end
      end
    readers =
      Array.new(2) do
        Thread.new do
          200.times.all? { object.read == :correct && stable.read == :correct && object.answer == :correct }
        end
      end
    writer.value
    readers.map(&:value).should == [true, true]
  end

  it 'traces and copies ivars that fit inside an ordinary object' do
    holder = Object.new
    holder.instance_variable_set(:@first, String.new('first'))
    holder.instance_variable_set(:@second, String.new('second'))
    copy = holder.dup

    holder.remove_instance_variable(:@first).should == 'first'
    holder.instance_variable_set(:@third, String.new('third'))
    copy.instance_variable_set(:@extra, String.new('extra'))
    GC.start

    holder.instance_variables.sort.should == %i[@second @third]
    holder.instance_variable_get(:@second).should == 'second'
    holder.instance_variable_get(:@third).should == 'third'
    copy.instance_variable_get(:@first).should == 'first'
    copy.instance_variable_get(:@second).should == 'second'
    copy.instance_variable_get(:@extra).should == 'extra'
  end

  describe '#instance_variables' do
    it 'returns an array of all instance variable names' do
      Foo.new(1).instance_variables.sort.should == %i[@x @y]
    end

    it 'returns an empty array when the object is an integer' do
      1.instance_variables.should == []
    end
  end

  describe '#instance_variable_get' do
    it 'returns the value of an instance variable on an object' do
      foo = Foo.new(10)
      foo.instance_variable_get(:@x).should == 10
    end

    it 'returns nil when the object is an integer' do
      1.instance_variable_get(:@x).should == nil
    end
  end

  describe '#instance_variable_set' do
    it 'sets the value of an instance variable on an object' do
      foo = Foo.new(10)
      foo.instance_variable_set(:@x, 20).should == 20
      foo.x.should == 20
    end

    it 'raises an error when the object is an integer' do
      -> { 1.instance_variable_set(:@x, 20) }.should raise_error(FrozenError, "can't modify frozen Integer: 1")
    end

    it 'raises an error when the object is a frozen' do
      o = Object.new
      o.instance_variable_set(:@x, 10)
      o.freeze
      -> { o.instance_variable_set(:@x, 20) }.should raise_error(
                   FrozenError,
                   "can't modify frozen Object: #{o.inspect}",
                 )
    end
  end
end
