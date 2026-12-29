require_relative '../spec_helper'

def foo
  'foo'
end

def double(x)
  x * 2
end

def mul(x, y, z)
  x * y * z
end

def block_test
  yield
end

def block_with_args_test
  yield 1, 2, 3
end

def block_with_args_test2
  yield 4, 5
end

def block_arg_test(a, b, &block)
  [a, b, block.call]
end

def block_arg_is_nil(&block)
  block
end

def block_given_test_bar
  yield 'bar'
end

def block_given_test_foo
  block_given_test_bar { yield 'foo' if block_given? }
end

def block_given_test_baz
  block_given_test_foo
end

def default(x = 1)
  x
end

def default_calling_another_method(x = default)
  x
end

def default_calling_another_method2(x = default(2))
  x
end

def default_after_regular(x, y = 2)
  [x, y]
end

def default_with_splat_last(x, y = 2, *rest)
  [x, y, rest]
end

def only_default_with_splat_last(x = 2, *rest)
  [x, rest]
end

def default_nils(x = nil, y = nil)
  [x, y]
end

class Foo
  def foo
    'instance method foo'
  end

  def self.foo1
    'class method foo'
  end

  def Foo.foo2
    'class method foo2'
  end
end

class Bar
  define_method :bar do
    'bar'
  end
end

class YieldToBlock
  def yield_to_block
    yield
  end
end

class BlockPassTest < YieldToBlock
  def yield_to_block(&b)
    super(&b)
  end
end

describe 'method' do
  it 'can be called' do
    foo.should == 'foo'
  end

  it 'can receive arguments' do
    double(3).should == 6
    mul(1, 2, 3).should == 6
  end

  it 'raises an error when there are not enough arguments' do
    -> { double }.should raise_error(ArgumentError, 'wrong number of arguments (given 0, expected 1)')
    -> { default_after_regular }.should raise_error(ArgumentError, 'wrong number of arguments (given 0, expected 1..2)')
  end

  it 'raises an error when there are too many arguments' do
    -> { double(1, 2) }.should raise_error(ArgumentError, 'wrong number of arguments (given 2, expected 1)')
    -> { default_after_regular(1, 2, 3) }.should raise_error(
                 ArgumentError,
                 'wrong number of arguments (given 3, expected 1..2)',
               )
  end

  it 'can receive and yield to a block' do
    r = block_test { 1 }
    r.should == 1
    x = 2
    r = block_test { x }
    r.should == 2
  end

  it 'can receive a block as a Proc argument' do
    r = block_arg_test(1, 2) { 3 }
    r.should == [1, 2, 3]
    r = block_arg_is_nil
    r.should == nil
    r = block_arg_is_nil(&nil)
    r.should == nil
  end

  it 'evaluates a conditional block argument after the positional arguments' do
    events = []
    callback = -> { events << :callback }
    receiver =
      lambda do |arg, &block|
        block.call
        arg
      end

    result =
      receiver.call(
        events << :argument,
        &(
          if events == [:argument]
            events << :block_argument
            callback
          end
        )
      )
    result.should.equal?(events)
    events.should == %i[argument block_argument callback]
  end

  it 'returns true if a block was passed to the method' do
    block_given_test_foo.should == nil
    block_given_test_foo { 1 }.should == 1
    block_given_test_baz.should == nil
    block_given_test_baz { 1 }.should == nil
  end

  it 'raises an error when trying to yield without a block' do
    -> { YieldToBlock.new.yield_to_block }.should raise_error(LocalJumpError)
  end

  it 'can call super with a block arg' do
    t = BlockPassTest.new
    it_worked = false
    t.yield_to_block { it_worked = true }
    it_worked.should == true
  end

  it 'can yield args to a block' do
    r = block_with_args_test { |x, y, z| [x, y, z] }
    r.should == [1, 2, 3]
    r = block_with_args_test2 { |x, y, z| [x, y, z] }
    r.should == [4, 5, nil]
    r = block_with_args_test2 { |x| [x] }
    r.should == [4]
  end

  it 'can be an instance method' do
    Foo.new.foo.should == 'instance method foo'
  end

  it 'can be a class method' do
    Foo.foo1.should == 'class method foo'
    Foo.foo2.should == 'class method foo2'
  end

  it 'can define a method dynamically' do
    Bar.new.bar.should == 'bar'
  end

  it 'can have default arguments' do
    default.should == 1
    default(2).should == 2
    default_after_regular(1).should == [1, 2]
    default_after_regular(2).should == [2, 2]
    default_after_regular(2, 3).should == [2, 3]
    default_with_splat_last(2).should == [2, 2, []]
    default_with_splat_last(2, 3).should == [2, 3, []]
    only_default_with_splat_last.should == [2, []]
    only_default_with_splat_last(1).should == [1, []]
    default_calling_another_method.should == 1
    default_calling_another_method2.should == 2
    default_nils.should == [nil, nil]
    default_nils(1).should == [1, nil]
    default_nils(1, 2).should == [1, 2]
    out = `#{NAT_BINARY} -e "def circular_argument_reference(a = a); p a; end; circular_argument_reference" 2>&1`
    out.should =~ /^nil$/
  end

  def default_first1(x = 1)
    x
  end

  def default_first2(a = 1, b = 2, c = 3, v, w, x, y, z)
    [a, b, c, v, w, x, y, z]
  end

  def default_first3(a = 1, b, c, v, w, x, y, z)
    [a, b, c, v, w, x, y, z]
  end

  it 'can have default arguments first' do
    default_first1.should == 1
    default_first1(2).should == 2
    default_first2(4, 5, 6, 7, 8).should == [1, 2, 3, 4, 5, 6, 7, 8]
    default_first2(0, 4, 5, 6, 7, 8).should == [0, 2, 3, 4, 5, 6, 7, 8]
    default_first2(0, 1, 4, 5, 6, 7, 8).should == [0, 1, 3, 4, 5, 6, 7, 8]
    default_first2(0, 1, 2, 4, 5, 6, 7, 8).should == [0, 1, 2, 4, 5, 6, 7, 8]
    default_first3(2, 3, 4, 5, 6, 7, 8).should == [1, 2, 3, 4, 5, 6, 7, 8]
    default_first3(0, 2, 3, 4, 5, 6, 7, 8).should == [0, 2, 3, 4, 5, 6, 7, 8]
  end

  def destructuring((a, b), c)
    [a, b, c]
  end

  it 'can destructure arguments' do
    destructuring([1, 2], 3).should == [1, 2, 3]
    destructuring([1], 3).should == [1, nil, 3]
    destructuring([], 3).should == [nil, nil, 3]
    destructuring(nil, 3).should == [nil, nil, 3]
  end

  def destructuring_with_splat((a, *b), c)
    [a, b, c]
  end

  it 'can destructure arguments with a splat' do
    destructuring_with_splat([1, 2, 3], 3).should == [1, [2, 3], 3]
    destructuring_with_splat([1, 2], 3).should == [1, [2], 3]
    destructuring_with_splat([1], 3).should == [1, [], 3]
    destructuring_with_splat([], 3).should == [nil, [], 3]
    destructuring_with_splat(nil, 3).should == [nil, [], 3]
  end

  def splat_first(*splat, x, y)
    [splat, x, y]
  end

  def blank_splat_first(*, x, y)
    [x, y]
  end

  it 'can have a splat first' do
    splat_first(1, 2, 3, 4).should == [[1, 2], 3, 4]
    blank_splat_first(1, 2, 3, 4).should == [3, 4]
  end

  def splat_middle(x, *splat, y)
    [x, splat, y]
  end

  def blank_splat_middle(x, *, y)
    [x, y]
  end

  it 'can have a splat in the middle' do
    splat_middle(1, 2, 3, 4).should == [1, [2, 3], 4]
    blank_splat_middle(1, 2, 3, 4).should == [1, 4]
  end

  def anonymous_splat_forward_receiver(*args)
    args
  end

  def anonymous_splat_forwarding_middle(a, *, b)
    anonymous_splat_forward_receiver(*)
  end

  def anonymous_splat_forwarding_first(*, a)
    anonymous_splat_forward_receiver(*)
  end

  def anonymous_splat_forwarding_last(a, *)
    anonymous_splat_forward_receiver(*)
  end

  it 'forwards splats' do
    anonymous_splat_forwarding_middle(1, 2, 3, 4, 5).should == [2, 3, 4]
    anonymous_splat_forwarding_first(1, 2, 3, 4, 5).should == [1, 2, 3, 4]
    anonymous_splat_forwarding_last(1, 2, 3, 4, 5).should == [2, 3, 4, 5]
  end

  def method_name
    __method__
  end

  def method_name_via_send
    send(:__method__)
  end

  def method_name_from_block
    [1].map { __method__ }
  end

  it 'knows its own name' do
    method_name.should == :method_name
    method_name_via_send.should == :method_name_via_send
    method_name_from_block.should == [:method_name_from_block]
  end

  it 'can be called on a module included in a module included in a class' do
    module A
      def a
        'a'
      end
    end

    module B
      include A
    end

    class C
      include B
    end

    C.new.a.should == 'a'
  end

  describe '#methods' do
    it 'returns all the methods defined on the object' do
      module M1
        def m1
        end
      end

      class C1
        include M1
        def c1
        end
      end

      class C2 < C1
        def c2
        end
      end

      o1 = C2.new
      o1.methods.should include(:c1, :c2, :m1)

      o2 = C2.new
      def o2.s1
      end
      o2.methods.should include(:c1, :c2, :m1, :s1)
    end
  end

  describe '#method_defined?' do
    it 'returns true for regular methods' do
      Foo.method_defined?(:foo).should == true
    end

    it 'returns false for class methods' do
      Foo.method_defined?('foo1').should == false
      Foo.method_defined?(:foo2).should == false
    end

    it 'returns false for undefined (removed) methods' do
      NilClass.method_defined?('new').should == false
    end
  end

  describe '#respond_to?' do
    it 'works for class methods' do
      Foo.respond_to?('foo1').should == true
      Foo.respond_to?(:foo2).should == true
      Foo.respond_to?('xxx').should == false
    end

    it 'works for instance methods' do
      Foo.new.respond_to?('foo').should == true
      Foo.new.respond_to?(:xxx).should == false
      Bar.new.respond_to?('bar').should == true
      Bar.new.respond_to?(:xxx).should == false
    end

    it 'returns false for undefined methods' do
      NilClass.respond_to?('new').should == false
    end
  end

  describe '#method' do
    it 'returns a method object' do
      Foo.new.method(:foo).should be_an_instance_of(Method)
      Foo.new.method(:foo).owner.should == Foo
      Foo.new.method('foo').should be_an_instance_of(Method)
      Foo.new.method('foo').inspect.should =~ /^#<Method: Foo#foo.*>$/
      Foo.method('foo1').inspect.should =~ /^#<Method: Foo.foo1.*>$/
      Foo.method('foo1').owner.should == Foo.singleton_class
    end
  end
end

def method_with_kwargs1(a, b:)
  [a, b]
end

def method_with_kwargs2(a, b:, c:)
  [a, b, c]
end

def method_with_kwargs3(a, b:, c: 'c')
  [a, b, c]
end

def method_with_kwargs4(a, b: 'b', c:)
  [a, b, c]
end

def method_with_kwargs5(a, b: 'b')
  [a, b]
end

def method_with_kwargs6(a: 'a', b: 'b')
  [a, b]
end

def method_with_kwargs7(a:)
  [a]
end

def method_with_kwargs8(a:, b: nil)
  [a, b]
end

def method_with_kwargs9(a = 1, b: 2)
  [a, b]
end

def method_with_kwargs10(a = 1, **)
  [a]
end

def method_with_kwargs11(a:, **b)
  [a, b]
end

def method_with_kwargs12(*a, b: nil)
  [a, b]
end

def method_with_kwargs13(a = nil, b = nil, **kwargs)
  [a, b, kwargs]
end

def method_with_kwargs14(a = '', **kwargs)
  [a, kwargs]
end

def method_forwarding_kwargs_receiver(a: nil, **kwargs)
  [a, kwargs]
end

def method_forwarding_kwargs(a: 1, **)
  method_forwarding_kwargs_receiver(a:, **)
end

def method_implicit_kwargs(*args)
  args
end

def method_no_kwargs(*args, **nil)
  args
end

describe 'method with keyword args' do
  it 'accepts keyword args' do
    method_with_kwargs1(1, b: 2).should == [1, 2]
    method_with_kwargs2(1, b: 2, c: 3).should == [1, 2, 3]
    method_with_kwargs3(1, b: 2, c: 3).should == [1, 2, 3]
    method_with_kwargs3(1, b: 2).should == [1, 2, 'c']
    method_with_kwargs4(1, b: 2, c: 3).should == [1, 2, 3]
    method_with_kwargs4(1, c: 3).should == [1, 'b', 3]
    method_with_kwargs5({ z: 1 }).should == [{ z: 1 }, 'b']
    method_with_kwargs6.should == %w[a b]
    method_with_kwargs6(a: 1).should == [1, 'b']
    method_with_kwargs6(a: 1, b: 2).should == [1, 2]
    method_with_kwargs8(a: 1).should == [1, nil]
    method_with_kwargs9.should == [1, 2]
    method_with_kwargs9('a').should == ['a', 2]
    method_with_kwargs9({ b: 'b' }).should == [{ b: 'b' }, 2]
    method_with_kwargs9(b: 'b').should == [1, 'b']
    method_with_kwargs9('a', b: 'b').should == %w[a b]
    method_with_kwargs10(b: 'b').should == [1]
    method_with_kwargs11(a: 'a', b: 'b').should == ['a', { b: 'b' }]
    method_with_kwargs12(1, 2).should == [[1, 2], nil]
    method_with_kwargs12(1, 2, b: 3).should == [[1, 2], 3]
    method_with_kwargs13.should == [nil, nil, {}]
    method_with_kwargs13('a').should == ['a', nil, {}]
    method_with_kwargs13('a', 'b').should == ['a', 'b', {}]
    method_with_kwargs13('a', c: 'c').should == ['a', nil, { c: 'c' }]
    method_with_kwargs13(c: 'c').should == [nil, nil, { c: 'c' }]
    method_with_kwargs13('a', 'b', c: 'c').should == ['a', 'b', { c: 'c' }]
    method_with_kwargs14.should == ['', {}]
    method_with_kwargs14(a: 1).should == ['', { a: 1 }]
    method_with_kwargs14([]).should == [[], {}]
  end

  it 'anonymously forward keyword args' do
    method_forwarding_kwargs(b: 2, c: 3).should == [1, { b: 2, c: 3 }]
    method_forwarding_kwargs(a: 2, b: 2, c: 3).should == [2, { b: 2, c: 3 }]
  end

  it 'accepts hash key shorthand' do
    b = 2
    method_with_kwargs1(1, b:).should == [1, 2]
  end

  it 'accepts a keyword splat' do
    h = { a: 2 }
    method_with_kwargs6(**h).should == [2, 'b']
    method_with_kwargs6(**h, a: 3).should == [3, 'b']
    method_with_kwargs6(a: 0, **h).should == [2, 'b']
    method_with_kwargs6(**h, b: 3).should == [2, 3]
  end

  it 'raises an error when there are too many positional arguments' do
    -> { method_with_kwargs1(1, 2, b: 3) }.should raise_error(
                 ArgumentError,
                 'wrong number of arguments (given 2, expected 1; required keyword: b)',
               )
    [
      [:method_with_kwargs2, 'wrong number of arguments (given 3, expected 1; required keywords: b, c)'],
      [:method_with_kwargs3, 'wrong number of arguments (given 3, expected 1; required keyword: b)'],
      [:method_with_kwargs4, 'wrong number of arguments (given 3, expected 1; required keyword: c)'],
      [:method_with_kwargs5, 'wrong number of arguments (given 3, expected 1)'],
      [:method_with_kwargs6, 'wrong number of arguments (given 3, expected 0)'],
      [:method_with_kwargs7, 'wrong number of arguments (given 3, expected 0; required keyword: a)'],
      [:method_with_kwargs8, 'wrong number of arguments (given 3, expected 0; required keyword: a)'],
      [:method_with_kwargs9, 'wrong number of arguments (given 3, expected 0..1)'],
      [:method_with_kwargs10, 'wrong number of arguments (given 3, expected 0..1)'],
      [:method_with_kwargs11, 'wrong number of arguments (given 3, expected 0; required keyword: a)'],
      # method_with_kwargs12 has a splat parameter
      [:method_with_kwargs13, 'wrong number of arguments (given 3, expected 0..2)'],
      [:method_with_kwargs14, 'wrong number of arguments (given 3, expected 0..1)'],
    ].each do |method_name, error_message|
      -> { send(method_name, 0, 1, 2, b: 3) }.should raise_error(ArgumentError, error_message)
    end
  end

  it 'raises an error when a required keyword argument is not supplied' do
    -> { method_with_kwargs1(0) }.should raise_error(ArgumentError, 'missing keyword: :b')
    -> { method_with_kwargs2(0) }.should raise_error(ArgumentError, 'missing keywords: :b, :c')
    -> { method_with_kwargs3(0) }.should raise_error(ArgumentError, 'missing keyword: :b')
    -> { method_with_kwargs4(0) }.should raise_error(ArgumentError, 'missing keyword: :c')
    -> { method_with_kwargs7 }.should raise_error(ArgumentError, 'missing keyword: :a')
    -> { method_with_kwargs8 }.should raise_error(ArgumentError, 'missing keyword: :a')
    -> { method_with_kwargs11 }.should raise_error(ArgumentError, 'missing keyword: :a')
    -> { proc { |a, b:, c:| }.call }.should raise_error(ArgumentError, 'missing keywords: :b, :c')
  end

  it 'raises an error when an extra keyword argument is supplied' do
    -> { method_with_kwargs1(1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs2(1, b: 2, c: 3, d: 4) }.should raise_error(ArgumentError, 'unknown keyword: :d')
    -> { method_with_kwargs3(1, b: 2, c: 3, d: 4) }.should raise_error(ArgumentError, 'unknown keyword: :d')
    -> { method_with_kwargs4(1, b: 2, c: 3, d: 4) }.should raise_error(ArgumentError, 'unknown keyword: :d')
    -> { method_with_kwargs5(1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs6(a: 1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs7(a: 1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keywords: :b, :c')
    -> { method_with_kwargs8(a: 1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs9(1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs10(1, b: 2, c: 3) }.should_not raise_error
    -> { method_with_kwargs11(a: 1, b: 2, c: 3) }.should_not raise_error
    -> { method_with_kwargs12(1, b: 2, c: 3) }.should raise_error(ArgumentError, 'unknown keyword: :c')
    -> { method_with_kwargs13(1, 2, c: 3) }.should_not raise_error
    -> { method_with_kwargs14(1, b: 2, c: 3) }.should_not raise_error
  end

  it 'reports missing keywords first and keeps unknown keywords in call order' do
    -> { method_with_kwargs2(1, z: 3, y: 4) }.should raise_error(ArgumentError, 'missing keywords: :b, :c')
    -> { method_with_kwargs2(1, z: 3, c: 4, y: 5, b: 6) }.should raise_error(ArgumentError, 'unknown keywords: :z, :y')
  end

  it 'copies keyword rest in order and keeps non-symbol keys' do
    source = { :last => 1, 'a' => 2, :a => 3, :first => 4 }
    named, rest = method_forwarding_kwargs_receiver(**source)

    named.should == 3
    rest.keys.should == [:last, 'a', :first]
    rest.delete(:last).should == 1
    source.should == { :last => 1, 'a' => 2, :a => 3, :first => 4 }
  end

  it 'adds keyword arguments to args splat if no keywords are mentioned in the method signature' do
    method_implicit_kwargs(1, 2, a: 3).should == [1, 2, { a: 3 }]
  end

  it 'raises an error when keyword arguments are provided, but not allowed' do
    -> { method_no_kwargs(1, 2, a: 3) }.should raise_error(ArgumentError)
    -> { method_no_kwargs(1, 2, **{}) }.should_not raise_error
  end

  ruby_version_is ''...'3.3' do
    it 'raises an error when the method is not defined' do
      class Foo
      end
      -> { Foo.new.not_a_method }.should raise_error(NoMethodError, /undefined method `not_a_method' for #<Foo:0x.+>/)
    end

    it 'does not loop infinitely when trying to call inspect on BasicObject' do
      -> { BasicObject.new.inspect }.should raise_error(
                   NoMethodError,
                   /undefined method `inspect' for #<BasicObject:0x.+>/,
                 )
    end

    it 'raises an error when the class method is not defined' do
      class Foo
      end
      -> { Foo.not_a_method }.should raise_error(NoMethodError, /undefined method `not_a_method' for Foo:Class/)
    end

    it 'raises an error when the module method is not defined' do
      module Baz
      end
      -> { Baz.not_a_method }.should raise_error(NoMethodError, /undefined method `not_a_method' for Baz:Module/)
    end

    it 'raises an error when the method of a singleton object is not defined' do
      -> { true.not_a_method }.should raise_error(NoMethodError, /undefined method `not_a_method' for true:TrueClass/)
      -> { false.not_a_method }.should raise_error(
                   NoMethodError,
                   /undefined method `not_a_method' for false:FalseClass/,
                 )
      -> { nil.not_a_method }.should raise_error(NoMethodError, /undefined method `not_a_method' for nil:NilClass/)
      -> { not_a_method() }.should raise_error(NoMethodError, /undefined method `not_a_method' for main:Object/)
    end
  end

  ruby_version_is '3.3'...'3.4' do
    it 'raises an error when the method is not defined' do
      class Foo
      end
      -> { Foo.new.not_a_method }.should raise_error(
                   NoMethodError,
                   "undefined method `not_a_method' for an instance of Foo",
                 )
    end

    it 'does not loop infinitely when trying to call inspect on BasicObject' do
      -> { BasicObject.new.inspect }.should raise_error(
                   NoMethodError,
                   "undefined method `inspect' for an instance of BasicObject",
                 )
    end

    it 'raises an error when the class method is not defined' do
      class Foo
      end
      -> { Foo.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for class Foo")
    end

    it 'raises an error when the module method is not defined' do
      module Baz
      end
      -> { Baz.not_a_method }.should raise_error(NoMethodError, "undefined method `not_a_method' for module Baz")
    end

    it 'raises an error when the method of a singleton object is not defined' do
      -> { true.not_a_method }.should raise_error(NoMethodError, "undefined method `not_a_method' for true")
      -> { false.not_a_method }.should raise_error(NoMethodError, "undefined method `not_a_method' for false")
      -> { nil.not_a_method }.should raise_error(NoMethodError, "undefined method `not_a_method' for nil")
      -> { not_a_method() }.should raise_error(NoMethodError, "undefined method `not_a_method' for main")
    end
  end

  ruby_version_is '3.4' do
    it 'raises an error when the method is not defined' do
      class Foo
      end
      -> { Foo.new.not_a_method }.should raise_error(
                   NoMethodError,
                   "undefined method 'not_a_method' for an instance of Foo",
                 )
    end

    it 'does not loop infinitely when trying to call inspect on BasicObject' do
      -> { BasicObject.new.inspect }.should raise_error(
                   NoMethodError,
                   "undefined method 'inspect' for an instance of BasicObject",
                 )
    end

    it 'raises an error when the class method is not defined' do
      class Foo
      end
      -> { Foo.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for class Foo")
    end

    it 'raises an error when the module method is not defined' do
      module Baz
      end
      -> { Baz.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for module Baz")
    end

    it 'raises an error when the method of a singleton object is not defined' do
      -> { true.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for true")
      -> { false.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for false")
      -> { nil.not_a_method }.should raise_error(NoMethodError, "undefined method 'not_a_method' for nil")
      -> { not_a_method() }.should raise_error(NoMethodError, "undefined method 'not_a_method' for main")
    end
  end
end

class ForwardingParent
  def forward(*args, **keywords, &block)
    [args, keywords, block&.call]
  end

  alias deferred_super forward
  alias implicit forward
end

class ForwardingChild < ForwardingParent
  def forward(leading = :default, ...)
    super(leading, *[:extra], ...)
  end

  def delegate(receiver, ...)
    receiver&.forward(:extra, ...)
  end

  def defer(receiver, leading, ...)
    -> { receiver.forward(leading, ...) }
  end

  def implicit(first, ...)
    first = :changed
    super
  end

  def deferred_super(...)
    -> { super(...) }
  end
end

class ForwardingProxy
  def method_missing(name, ...)
    [1, 2, 3].send(name, ...)
  end
end

describe 'forwarding with leading arguments' do
  it 'forwards arguments and a block through method_missing and send' do
    proxy = ForwardingProxy.new
    proxy.take(2).should == [1, 2]
    proxy.fetch(5) { |i| i * 2 }.should == 10
  end

  it 'passes reassigned parameters and the remaining arguments through bare super' do
    ForwardingChild.new.implicit(:first, :last, flag: true) { :block }.should ==
      [%i[changed last], { flag: true }, :block]
  end

  it 'prepends explicit and splatted arguments to the remaining super arguments' do
    ForwardingChild.new.forward(:first, :last, flag: true) { :block }.should ==
      [%i[first extra last], { flag: true }, :block]
    ForwardingChild.new.forward(flag: true).should == [%i[default extra], { flag: true }, nil]
  end

  it 'keeps a positional hash positional and forwards the block through a safe call' do
    receiver = ForwardingParent.new
    child = ForwardingChild.new
    child.delegate(receiver, { flag: true }) { :block }.should == [[:extra, { flag: true }], {}, :block]
    child.delegate(nil, flag: true) { raise 'unexpected block call' }.should == nil
  end

  it 'captures forwarding arguments in a block that outlives the method' do
    receiver = ForwardingParent.new
    child = ForwardingChild.new
    deferred = child.defer(receiver, :first, :last, flag: true) { :block }
    deferred.call.should == [%i[first last], { flag: true }, :block]
    child.defer(receiver, :first, { flag: true }).call.should == [[:first, { flag: true }], {}, nil]
  end

  it 'forwards arguments to super from a block that outlives the method' do
    deferred = ForwardingChild.new.deferred_super(:first, flag: true) { :block }
    deferred.call.should == [[:first], { flag: true }, :block]
  end
end

def returns_arg(arg)
  arg
end

describe 'safe navigation operator' do
  it 'returns nil if the receiver is nil, otherwise calls the method' do
    returns_arg(nil)&.first.should be_nil
    returns_arg([1])&.first.should == 1
  end
end

def splat(*args)
end

def splat_after_required(a, *args)
end

def splat_before_required(*args, a)
end

describe 'Method' do
  describe '#arity' do
    it 'works' do
      method(:foo).arity.should == 0
      method(:double).arity.should == 1
      method(:default).arity.should == -1
      method(:splat).arity.should == -1
      method(:splat_after_required).arity.should == -2
      method(:splat_before_required).arity.should == -2
      method(:default_after_regular).arity.should == -2
      method(:default_with_splat_last).arity.should == -2
      method(:block_arg_test).arity.should == 2
      method(:method_with_kwargs1).arity.should == 2
      method(:method_with_kwargs2).arity.should == 2
      method(:method_with_kwargs3).arity.should == 2
      method(:method_with_kwargs4).arity.should == 2
      method(:method_with_kwargs5).arity.should == -2
      method(:method_with_kwargs6).arity.should == -1
      method(:method_with_kwargs7).arity.should == 1
      method(:method_with_kwargs8).arity.should == 1
      method(:method_with_kwargs9).arity.should == -1
      method(:method_implicit_kwargs).arity.should == -1
      method(:method_no_kwargs).arity.should == -1
    end
  end
end

describe 'UnboundMethod#parameters' do
  it 'reflects positional and keyword parameters in declaration order' do
    method(:method_with_kwargs3).unbind.parameters.should == [%i[req a], %i[keyreq b], %i[key c]]
  end
end

describe 'method taking a block as a proc' do
  def method1
    yield
  end

  def method2(&block)
    block.call
  end

  it 'passes the block through yield and a proc' do
    var = 1
    result = method1 { method2 { var } }
    result.should == 1
  end
end
