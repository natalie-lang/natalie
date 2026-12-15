require_relative '../spec_helper'
require 'forwardable'

module ForwardableTest
  TARGET = %w[one two]

  class Target
    def combine(value, suffix:, &block)
      block.call(value + suffix)
    end
  end
end

describe 'Forwardable' do
  it 'defines a method that forwards positional arguments, keywords, and a block' do
    klass =
      Class.new do
        extend Forwardable

        def initialize
          @target = ForwardableTest::Target.new
        end

        def_delegator :@target, :combine, :forward
      end

    klass.new.forward('note', suffix: 'book', &:upcase).should == 'NOTEBOOK'
  end

  it 'delegates through an explicit self receiver' do
    klass =
      Class.new do
        extend Forwardable

        def_delegator 'self.class', :name, :class_name
      end

    klass.new.class_name.should == klass.name
  end

  it 'delegates through a private method or a qualified constant' do
    klass =
      Class.new do
        extend Forwardable

        def_delegator :target, :size
        def_delegator 'ForwardableTest::TARGET', :[], :item

        private

        def target
          [1, 2, 3]
        end
      end

    klass.new.size.should == 3
    klass.new.item(1).should == 'two'
  end
end

describe 'SingleForwardable' do
  it 'defines a delegate on the individual object' do
    object = Object.new
    object.extend SingleForwardable
    object.instance_variable_set(:@target, { answer: 42 })
    object.def_delegator :@target, :[]

    object[:answer].should == 42
    Object.new.should_not.respond_to?(:[])
  end
end
