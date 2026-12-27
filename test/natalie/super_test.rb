require_relative '../spec_helper'

TOP_LEVEL_SUPER = -> { super }

module GreetingModule
  def greet_from_module
    'Hello from a module.'
  end
end

class Greeter
  include GreetingModule

  def greet
    'Hello.'
  end

  def greet_no_arg
    'Hello.'
  end

  def greet_by_name(name)
    "Hello, #{name}."
  end

  def greet_by_name_with_splat(*names)
    "Hello, #{names.join(' and ')}."
  end

  def greet_by_name_implicitly(name)
    "Hello, #{name}."
  end

  def greet_by_block_implicitly
    "Hello, #{yield}."
  end

  def greet_in_rescue
    'Hello.'
  end

  def greet_in_block
    'Hello from the block.'
  end

  def greet_using_block
    yield
  end

  def greet_from_module
    super
  end

  def greet_without_super
    super
  end

  def greet_with_keyword(value:)
    value
  end

  def greet_with_keyword_implicitly(value:)
    value
  end
end

class PirateGreeter < Greeter
  def greet
    "ARRRR. #{super}"
  end

  alias aliased_greet greet

  def greet_no_arg(_arg)
    "ARRRR. #{super()}"
  end

  def greet_by_name(name)
    "ARRRR. #{super name}"
  end

  def greet_by_name_with_splat(*names)
    "ARRRR. #{super *names, **{}}"
  end

  def greet_by_name_implicitly(name)
    "ARRRR. #{super}"
  end

  def greet_by_block_implicitly
    "ARRR. #{super}"
  end

  def greet_in_rescue
    begin
      "ARRRR. #{super}"
    rescue StandardError
    end
  end

  def yield_to_block
    yield
  end

  def greet_in_block
    yield_to_block { "ARRRR. #{super}" }
  end

  def greet_using_block
    super { 'ARRRR. Hello using a block.' }
  end

  def greet_with_keyword
    super(value: 'ARRRRR')
  end

  def greet_with_keyword_implicitly(value:)
    [super, super]
  end
end

class UppercasePirateGreeter < PirateGreeter
  def greet
    super.upcase
  end
end

describe 'super' do
  it 'forwards the enclosing method block when called inside a block' do
    parent =
      Class.new do
        def probe(value)
          block_given? ? yield(value) : :no_block
        end
      end
    child =
      Class.new(parent) do
        def probe(value)
          [nil].map { [nil].map { super }.first }.first
        end
      end
    receiver = child.new
    receiver.probe(:forwarded) { |value| value }.should == :forwarded
    receiver.probe(:ignored).should == :no_block
  end

  it 'updates a warmed super lookup when an ancestor changes on another thread' do
    parent = Class.new { def probe = :original }
    child =
      Class.new(parent) do
        def probe
          super
        end
        alias copied probe
      end
    receiver = child.new
    3.times { receiver.copied.should == :original }
    Thread.new { parent.define_method(:probe) { :replacement } }.value
    GC.start
    receiver.copied.should == :replacement
    parent.prepend(Module.new { def probe = :prepended })
    receiver.copied.should == :prepended
  end

  it 'continues super lookup after the class where a copied method is installed' do
    source =
      Module.new do
        def probe
          @visits = (@visits || 0) + 1
          super
        end
      end
    parent =
      Class.new do
        include source
        attr_reader :visits
      end
    child = Class.new(parent) { define_method(:copied, source.instance_method(:probe)) }
    receiver = child.new

    -> { receiver.copied }.should raise_error(NoMethodError)
    receiver.visits.should == 2
  end

  it 'stops at an undef entry after a prepended method' do
    parent =
      Class.new do
        def probe
          :parent
        end
      end
    child = Class.new(parent) { undef_method :probe }
    wrapper =
      Module.new do
        def probe
          super
        end
      end
    child.prepend(wrapper)
    receiver = child.new

    -> { receiver.probe }.should raise_error(NoMethodError)
    child.define_method(:probe) { :replacement }
    receiver.probe.should == :replacement
  end

  it 'keeps forwarded positional arguments and keywords when the argument stack grows' do
    parent =
      Class.new do
        def collect(first, *rest, label:)
          [first, *rest, label, yield]
        end
      end
    child =
      Class.new(parent) do
        def collect(first, *rest, label:)
          super
        end

        def forward(...)
          collect(...)
        end
      end
    values = (1..450).to_a

    child.new.forward(*values, label: :keyword) { :block }.should == [*values, :keyword, :block]
  end

  it 'works without args' do
    greeter = PirateGreeter.new
    greeter.greet.should == 'ARRRR. Hello.'
  end

  it 'works with args' do
    greeter = PirateGreeter.new
    greeter.greet_by_name('Tim').should == 'ARRRR. Hello, Tim.'
  end

  it 'works with splat and empty keyword args' do
    greeter = PirateGreeter.new
    greeter.greet_by_name_with_splat('Tim', 'Herwin').should == 'ARRRR. Hello, Tim and Herwin.'
  end

  it 'works with implicit args' do
    greeter = PirateGreeter.new
    greeter.greet_by_name_implicitly('Tim').should == 'ARRRR. Hello, Tim.'
  end

  it 'works with implicit blocks' do
    greeter = PirateGreeter.new
    greeter.greet_by_block_implicitly { 'Tim' }.should == 'ARRR. Hello, Tim.'
  end

  it 'works with explicit empty args' do
    greeter = PirateGreeter.new
    greeter.greet_no_arg('Tim').should == 'ARRRR. Hello.'
  end

  it 'works inside a rescue block' do
    greeter = PirateGreeter.new
    greeter.greet_in_rescue.should == 'ARRRR. Hello.'
  end

  it 'works inside a block' do
    greeter = PirateGreeter.new
    greeter.greet_in_block.should == 'ARRRR. Hello from the block.'
  end

  it 'works using a block' do
    greeter = PirateGreeter.new
    greeter.greet_using_block.should == 'ARRRR. Hello using a block.'
  end

  it 'works with superclass of superclass' do
    greeter = UppercasePirateGreeter.new
    greeter.greet.should == 'ARRRR. HELLO.'
  end

  it 'works with modules' do
    greeter = Greeter.new
    greeter.greet_from_module.should == 'Hello from a module.'
  end

  it 'raises an error when there is no super' do
    greeter = Greeter.new
    -> { greeter.greet_without_super }.should raise_error(NoMethodError)
  end

  it 'works with an aliased method' do
    greeter = PirateGreeter.new
    greeter.aliased_greet.should == 'ARRRR. Hello.'
  end

  it 'works with keyword arguments' do
    greeter = PirateGreeter.new
    greeter.greet_with_keyword.should == 'ARRRRR'
    greeter.greet_with_keyword_implicitly(value: 'YEAH').should == %w[YEAH YEAH]
  end

  it 'raises outside a method' do
    defined?(super).should be_nil
    -> { TOP_LEVEL_SUPER.call }.should raise_error(NoMethodError, 'super called outside of method')
  end
end

describe 'super after instance_exec changes self' do
  it 'uses the original lookup chain and checks the destination class' do
    mixin =
      Module.new do
        attr_accessor :replacement

        def first
          replacement.instance_exec { super }
        end
      end
    receiver = Class.new(Array) { include mixin }.new
    receiver << :original
    receiver.replacement = receiver
    receiver.first.should == :original
    ruby_version_is '4.1' do
      receiver.replacement = [:replacement]
      receiver.first.should == :replacement
      receiver.replacement = Object.new
      -> { receiver.first }.should raise_error(TypeError, /Object \(expected Array\)/)
    end
  end
end

describe 'super from a bound module method' do
  it 'starts with the bound receiver even when a captured block changes self' do
    mixin =
      Module.new do
        def itself
          proc { super }
        end
      end
    original = []
    block = mixin.instance_method(:itself).bind_call(original)
    GC.start
    block.call.should.equal?(original)
    ruby_version_is '4.1' do
      42.instance_exec(&block).should == 42
    end
  end
end
