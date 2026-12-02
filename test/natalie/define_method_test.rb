require_relative '../spec_helper'

describe 'define_singleton_method' do
  it 'uses an explicit Proc body in preference to the attached block' do
    receiver = Object.new
    captured = String.new('captured')
    body = proc { |label:| [self, captured, label] }
    name = receiver.define_singleton_method('chosen', body) { raise 'unexpected body' }

    name.should == :chosen
    GC.start
    receiver.chosen(label: :keyword).should == [receiver, 'captured', :keyword]
  end

  it 'rebinds a copied method to a compatible singleton receiver' do
    klass =
      Class.new do
        def value
          @value
        end
      end
    source = klass.new
    source.instance_variable_set(:@value, :original)
    receiver = klass.new
    receiver.instance_variable_set(:@value, :receiver)
    bound = source.method(:value)
    unbound = klass.instance_method(:value)

    receiver.define_singleton_method(:from_method, bound)
    receiver.define_singleton_method(:from_unbound, unbound)
    GC.start
    receiver.from_method.should == :receiver
    receiver.from_unbound.should == :receiver
    source.value.should == :original

    unrelated = Object.new
    -> { unrelated.define_singleton_method(:foreign, bound) }.should raise_error(TypeError, /must be a subclass/)
    unrelated.should_not respond_to(:foreign)
  end

  it 'defines a new method on the object given a name and block' do
    obj = Object.new
    obj.define_singleton_method(:foo) { 'foo method' }
    obj.foo.should == 'foo method'
  end
end

describe 'define_method' do
  it 'copies method bodies only to a compatible, mutable class' do
    captured = :captured
    parent = Class.new { define_method(:original) { |label:| [captured, label] } }
    child = Class.new(parent)
    bound = parent.new.method(:original)
    unbound = parent.instance_method(:original)

    child.define_method('from_method', bound).should == :from_method
    child.define_method(:from_unbound, unbound).should == :from_unbound
    GC.start
    child.new.from_method(label: :bound).should == %i[captured bound]
    child.new.from_unbound(label: :unbound).should == %i[captured unbound]

    unrelated = Class.new
    -> { unrelated.define_method(:foreign, unbound) }.should raise_error(TypeError, /must be a subclass/)
    singleton = Object.new
    def singleton.original
      :singleton
    end
    -> { child.define_method(:foreign, singleton.method(:original)) }.should raise_error(TypeError, /singleton method/)

    child.freeze
    [bound, unbound].each { |body| -> { child.define_method(:rejected, body) }.should raise_error(FrozenError) }
    child.instance_methods(false).should_not include(:rejected)
  end

  it 'keeps the closure and original method alive through an alias' do
    build_receiver =
      lambda do
        captured = String.new('captured')
        klass =
          Class.new do
            define_method(:original) do
              Fiber.yield(:paused)
              [captured, __method__]
            end
            alias_method :renamed, :original
            remove_method :original
          end
        klass.new
      end
    receiver = build_receiver.call
    fiber = Fiber.new { receiver.renamed }

    fiber.resume.should == :paused
    GC.start
    fiber.resume.should == ['captured', :original]
  end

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
