# frozen_string_literal: true

require_relative '../spec_helper'

describe 'Object#dup' do
  it 'copies the class' do
    a = []
    a.dup.should be_an_instance_of(Array)
  end

  it 'produces a new object_id' do
    a = []
    a.dup.object_id.should != a.object_id
  end

  it 'copies the data' do
    [1, 2].dup.should == [1, 2]
    { 1 => 2 }.dup.should == { 1 => 2 }
    'foo'.dup.should == 'foo'
  end

  it 'copies instance variables' do
    a = []
    a.instance_variable_set(:@foo, 'foo')
    a.dup.instance_variable_get(:@foo).should == 'foo'
    h = {}
    h.instance_variable_set(:@foo, 'foo')
    h.dup.instance_variable_get(:@foo).should == 'foo'
    s = +''
    s.instance_variable_set(:@foo, 'foo')
    s.dup.instance_variable_get(:@foo).should == 'foo'
  end

  it 'gives initialize_dup an independent copy of plain object instance variables' do
    klass =
      Class.new do
        attr_accessor :value

        def initialize_dup(original)
          super
          @value += 1
        end
      end

    [0, 2].each do |extra|
      original = klass.new
      original.value = 41
      extra.times { |i| original.instance_variable_set(:"@extra_#{i}", i) }
      copy = original.dup
      copy.value.should == 42
      original.value.should == 41
      copy.instance_variables.should == original.instance_variables
    end
  end

  it 'does not copy the singleton class' do
    a = +'foo'
    a.define_singleton_method :bar do
      'bar'
    end
    -> { a.dup.bar }.should raise_error(NoMethodError)
  end

  it 'does not copy the frozen status' do
    a = 'foo'.freeze
    a.dup.frozen?.should be_false
  end
end
