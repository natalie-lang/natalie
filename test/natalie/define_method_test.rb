require_relative '../spec_helper'

describe 'define_singleton_method' do
  it 'defines a new method on the object given a name and block' do
    obj = Object.new
    obj.define_singleton_method(:foo) { 'foo method' }
    obj.foo.should == 'foo method'
  end
end

describe 'define_method' do
  it 'checks positional arity separately from required keywords' do
    klass = Class.new { define_method(:run) { |first, second = :default, label:| [first, second, label] } }
    receiver = klass.new

    receiver.run(:first, label: :keyword).should == %i[first default keyword]
    receiver.run(:first, :second, label: :keyword).should == %i[first second keyword]
    -> { receiver.run(label: :keyword) }.should raise_error(
                 ArgumentError,
                 'wrong number of arguments (given 0, expected 1..2; required keyword: label)',
               )
  end

  it 'calls method on method owner if block comes from another object' do
    class Bar
      class << self
        define_method(:new, &String.method(:new))
      end
    end
    Bar.new.class.should == String
  end
end
