require_relative '../spec_helper'

module M1
end

module M2
  include M1
end

class C1
  include M1
end

module M3
  include M2
  module M3A
    def m3a
      'm3a'
    end
  end
  class A
    def self.lexical_nesting = Module.nesting

    class << self
      include M3A
    end
  end
end

module M4
  include M1
  include M1
end

module M5
  prepend M1
  prepend M1
end

class C2 < C1
end

module ConstantAssignmentScope
end

describe 'Module' do
  describe '.include?' do
    it 'returns true if the module includes the given module' do
      M2.include?(M2).should == false
      M2.include?(M1).should == true
      M1.include?(M2).should == false
      M3.include?(M1).should == true
      C1.include?(M1).should == true
      C1.include?(M2).should == false
      C2.include?(M1).should == true
      -> { C1.include?(nil) }.should raise_error(TypeError)
    end
  end

  describe 'include' do
    it 'works on the singleton class' do
      M3::A.m3a.should == 'm3a'
    end

    it 'does not include the same module more than once' do
      M4.ancestors.count(M1).should == 1
    end

    it 'invalidates previously-cached method dispatch' do
      parent =
        Class.new do
          def include_dispatch_test
            'parent'
          end
        end
      child = Class.new(parent)
      mod =
        Module.new do
          def include_dispatch_test
            'module'
          end
        end
      instance = child.new
      10.times { instance.include_dispatch_test }
      instance.include_dispatch_test.should == 'parent'
      child.include(mod)
      instance.include_dispatch_test.should == 'module'
    end
  end

  describe 'prepend' do
    it 'does not prepend the same module more than once' do
      M5.ancestors.count(M1).should == 1
    end

    it 'invalidates previously-cached method dispatch' do
      klass =
        Class.new do
          def prepend_dispatch_test
            'class'
          end
        end
      mod =
        Module.new do
          def prepend_dispatch_test
            'module'
          end
        end
      instance = klass.new
      10.times { instance.prepend_dispatch_test }
      instance.prepend_dispatch_test.should == 'class'
      klass.prepend(mod)
      instance.prepend_dispatch_test.should == 'module'
    end
  end

  describe '#included_modules' do
    it 'keeps both occurrences when a module is included and prepended' do
      mod = Module.new
      target =
        Class.new do
          include mod
          prepend mod
        end

      target.included_modules.should == [mod, mod, *Object.included_modules]
    end

    it 'skips the receiver behind a prepend origin and never calls Ruby equality' do
      first = Module.new
      second = Module.new
      first.define_singleton_method(:==) { |_| raise 'unexpected comparison' }
      second.define_singleton_method(:==) { |_| raise 'unexpected comparison' }
      target =
        Module.new do
          include second
          prepend first
        end

      modules = target.included_modules
      modules.size.should == 2
      modules.first.should equal(first)
      modules.last.should equal(second)
      target.include?(target).should be_false
    end
  end

  it 'updates existing direct and indirect includers when a module gains mixins' do
    parent = Class.new { def mixin_order = [:parent] }
    middle = Module.new { def mixin_order = [:middle, *super] }
    bridge = Module.new { include middle }
    direct = Class.new(parent) { include middle }
    indirect = Class.new(parent) { include bridge }
    receivers = [direct.new, indirect.new]
    receivers.map { |receiver| receiver.mixin_order }.should == [%i[middle parent], %i[middle parent]]

    tail = Module.new { def mixin_order = [:tail, *super] }
    middle.include(tail)
    receivers.map { |receiver| receiver.mixin_order }.should == [%i[middle tail parent], %i[middle tail parent]]

    head = Module.new { def mixin_order = [:head, *super] }
    middle.prepend(head)
    GC.start

    direct.ancestors.take(5).should == [direct, head, middle, tail, parent]
    indirect.ancestors.take(6).should == [indirect, bridge, head, middle, tail, parent]
    receivers.map { |receiver| receiver.mixin_order }.should ==
      [%i[head middle tail parent], %i[head middle tail parent]]
  end

  it 'traces a growing includer list and gives module copies their own list' do
    shared = Module.new { def shared_marker = :shared }
    original = Module.new { include shared }
    copy = original.dup
    original_class = Class.new { include original }
    copy_class = Class.new { include copy }
    24.times { Class.new { include original } }
    GC.start

    original.include(Module.new { def original_marker = :original })
    copy.prepend(Module.new { def copy_marker = :copy })

    original_instance = original_class.new
    copy_instance = copy_class.new
    original_instance.shared_marker.should == :shared
    copy_instance.shared_marker.should == :shared
    original_instance.original_marker.should == :original
    copy_instance.copy_marker.should == :copy
    original_instance.respond_to?(:copy_marker).should be_false
    copy_instance.respond_to?(:original_marker).should be_false
  end

  describe '#class_variable_set' do
    it 'updates an inherited class variable whose value is nil' do
      parent = Class.new
      parent.class_variable_set(:@@shared, nil)
      parent.prepend(Module.new)
      child = Class.new(parent)

      child.class_variable_defined?(:@@shared).should be_true
      child.class_variable_get(:@@shared).should be_nil
      child.class_variable_set(:@@shared, false).should be_false
      parent.class_variable_get(:@@shared).should be_false
      child.class_variables(false).should == []
    end

    it 'checks whether the owner of an inherited variable is frozen' do
      parent = Class.new
      parent.class_variable_set(:@@shared, :initial)
      child = Class.new(parent).freeze
      child.class_variable_set(:@@shared, :updated).should == :updated
      parent.class_variable_get(:@@shared).should == :updated

      parent.freeze
      -> { Class.new(parent).class_variable_set(:@@shared, :rejected) }.should raise_error(FrozenError) { |error|
                   error.receiver.should equal(parent)
                 }
      parent.class_variable_get(:@@shared).should == :updated
    end

    it 'keeps local singleton variables separate from the attached class' do
      klass = Class.new
      klass.class_variable_set(:@@class_value, :class)
      singleton = klass.singleton_class
      singleton.class_variable_set(:@@local, nil).should be_nil
      singleton.class_variable_defined?(:@@local).should be_true
      singleton.class_variable_get(:@@local).should be_nil
      klass.class_variable_defined?(:@@local).should be_false
      singleton.class_variables.should == %i[@@local @@class_value]
      singleton.class_variables(nil).should == [:@@local]
      -> { singleton.remove_class_variable(:@@class_value) }.should raise_error(NameError)
      singleton.remove_class_variable(:@@local).should be_nil
      singleton.class_variable_defined?(:@@local).should be_false
    end

    it 'shares the module table and preserves order across copying and removal' do
      mod = Module.new
      including_class = Class.new { include mod }
      names = 80.times.map { |index| :"@@value_#{index}" }
      names.each_with_index { |name, index| mod.class_variable_set(name, String.new("value-#{index}")) }
      including_class.class_variable_set(names[1], false)
      mod.class_variable_get(names[1]).should be_false
      including_class.class_variables(true).should == names

      copy = mod.dup
      mod.remove_class_variable(names.first).should == 'value-0'
      names.drop(8).each { |name| mod.remove_class_variable(name) }
      mod.class_variable_set(names.first, nil)

      GC.start
      including_class.class_variables(true).should == names.take(8).drop(1) + [names.first]
      including_class.class_variable_defined?(names.first).should be_true
      including_class.class_variable_get(names.first).should be_nil
      copy.class_variables(false).should == names
      names.each_with_index do |name, index|
        copy.class_variable_get(name).should == (index == 1 ? false : "value-#{index}")
      end
    end
  end

  describe '#instance_methods' do
    it 'copies methods independently and shares mutations with including classes' do
      mod = Module.new
      parent =
        Class.new do
          def copied_method_0
            :parent
          end
        end
      including_class = Class.new(parent) { include mod }
      instance = including_class.new
      names = 80.times.map { |index| :"copied_method_#{index}" }
      names.each_with_index { |name, index| mod.define_method(name) { index } }
      copy = mod.dup
      copy.instance_methods(false).sort.should == mod.instance_methods(false).sort
      instance.public_send(names.last).should == 79
      instance.public_send(names.first).should == 0

      names.drop(8).each { |name| mod.send(:remove_method, name) }
      instance.respond_to?(names.last).should be_false
      mod.send(:private, names[1])
      mod.private_instance_methods(false).should include(names[1])
      instance.respond_to?(names[1]).should be_false
      mod.send(:remove_method, names.first)
      instance.public_send(names.first).should == :parent
      mod.define_method(names.first) { :replacement }
      instance.public_send(names.first).should == :replacement
      mod.send(:undef_method, names.first)
      instance.respond_to?(names.first).should be_false
      -> { mod.send(:remove_method, names.first) }.should raise_error(NameError)
      instance.respond_to?(names.first).should be_false

      GC.start
      copy_instance = Class.new { include copy }.new
      names.each_with_index { |name, index| copy_instance.public_send(name).should == index }
    end
  end

  it 'applies method-table changes in argument order' do
    klass =
      Class.new do
        def first = :first
        def last = :last
      end

    -> { klass.remove_method('first', :missing, :last) }.should raise_error(NameError)
    klass.instance_methods(false).should == [:last]
    klass.undef_method.should equal(klass)
    klass.undef_method('last', :to_s).should equal(klass)
    klass.new.respond_to?(:last).should be_false
    klass.new.respond_to?(:to_s).should be_false
  end

  it 'rejects method-table changes on a frozen class' do
    klass = Class.new { def original = :retained }
    klass.freeze

    -> { klass.remove_method(:original) }.should raise_error(FrozenError)
    -> { klass.undef_method(:original) }.should raise_error(FrozenError)
    -> { klass.class_eval { undef original } }.should raise_error(FrozenError)
    klass.new.original.should == :retained
  end

  %i[include prepend].each do |operation|
    feature = operation == :include ? :append_features : :prepend_features
    notification = operation == :include ? :included : :prepended

    describe "##{operation} hooks" do
      it 'runs private hooks for each module from right to left' do
        events = []
        modules =
          %i[first last].map do |name|
            mod = Module.new
            mod.define_singleton_method(feature) do |target|
              events << [name, :before, target.ancestors.include?(self)]
              super(target)
            end
            mod.define_singleton_method(notification) do |target|
              GC.start
              events << [name, :after, target.ancestors.include?(self)]
            end
            mod.singleton_class.send(:private, feature, notification)
            mod
          end
        target = Class.new

        target.send(operation, *modules).should equal(target)
        events.should ==
          [[:last, :before, false], [:last, :after, true], [:first, :before, false], [:first, :after, true]]
        target.ancestors.select { |ancestor| modules.include?(ancestor) }.should == modules
      end

      it 'validates every argument before calling any hooks' do
        mod = Module.new
        mod.define_singleton_method(feature) { |_| raise 'unexpected hook' }

        -> { Class.new.send(operation, 1, mod) }.should raise_error(
                     TypeError,
                     'wrong argument type Integer (expected Module)',
                   )
        -> { Class.new.send(operation, Class.new) }.should raise_error(TypeError)
        -> { Class.new.send(operation) }.should raise_error(ArgumentError)
      end

      it 'propagates throws from a feature hook and stops processing modules' do
        earlier = Module.new
        stopping = Module.new
        stopping.define_singleton_method(feature) { |_| throw :mixin_hook_exit, :stopped }
        stopping.define_singleton_method(notification) { |_| raise 'unexpected notification' }
        target = Class.new

        catch(:mixin_hook_exit) { target.send(operation, earlier, stopping) }.should == :stopped
        target.ancestors.should_not include(earlier)
        target.ancestors.should_not include(stopping)
      end

      it 'rejects cycles and frozen targets in the default feature hook' do
        mod = Module.new
        -> { mod.send(operation, mod) }.should raise_error(ArgumentError)
        -> { Class.new.freeze.send(operation, mod) }.should raise_error(FrozenError)
      end
    end
  end

  describe '#module_function' do
    it 'changes instance visibility before installing singleton copies' do
      mod =
        Module.new do
          def first = :first
          def last = :last
        end

      -> { mod.send(:module_function, :first, :missing, :last) }.should raise_error(NameError)
      mod.private_instance_methods(false).should == [:first]
      mod.respond_to?(:first).should be_false
      mod.respond_to?(:last).should be_false
    end

    it 'coerces names again when copying and returns the original arguments' do
      mod =
        Module.new do
          def first = :first
          def last = :last
        end
      name = Object.new
      name.define_singleton_method(:to_str) do
        GC.start
        mod.private_instance_methods(false).include?(:first) ? 'last' : 'first'
      end

      mod.send(:module_function, name).should equal(name)
      mod.private_instance_methods(false).should == [:first]
      mod.respond_to?(:first).should be_false
      mod.last.should == :last
    end

    it 'raises FrozenError for frozen modules and singleton classes' do
      mod = Module.new { def first = :first }
      mod.singleton_class.freeze

      -> { mod.send(:module_function, :first) }.should raise_error(FrozenError)
      mod.private_instance_methods(false).should == [:first]
      mod.respond_to?(:first).should be_false

      frozen_mod = Module.new { def first = :first }.freeze
      -> { frozen_mod.send(:module_function, :first) }.should raise_error(FrozenError)
      frozen_mod.public_instance_methods(false).should == [:first]
    end

    it 'can copy a private Object method onto the singleton class' do
      mod = Module.new
      mod.send(:module_function, :puts).should == :puts
      mod.singleton_methods(false).should include(:puts)
      mod.private_instance_methods(false).should_not include(:puts)
      mod.respond_to?(:puts).should be_true
    end

    it 'makes a public Object method private when the module is included' do
      mod = Module.new
      mod.send(:module_function, :to_s).should == :to_s
      mod.singleton_methods(false).should include(:to_s)
      instance = Class.new { include mod }.new
      instance.respond_to?(:to_s).should be_false
      instance.send(:to_s).should be_kind_of(String)
    end
  end

  describe 'constant mutation' do
    it 'checks frozen modules in Ruby argument order' do
      mod = Module.new
      mod.const_set(:Present, nil)
      mod.freeze

      -> { mod.private_constant }.should raise_error(FrozenError)
      -> { mod.public_constant(:Present) }.should raise_error(FrozenError)
      -> { mod.deprecate_constant(1) }.should raise_error(FrozenError)
      -> { mod.send(:remove_const, 1) }.should raise_error(TypeError)
      -> { mod.send(:remove_const, :invalid) }.should raise_error(NameError)
      -> { mod.send(:remove_const, :Present) }.should raise_error(FrozenError)
      mod.const_get(:Present, false).should be_nil
    end

    it 'applies visibility changes in argument order across name coercion' do
      mod = Module.new
      mod.const_set(:First, nil)
      mod.const_set(:Last, :last)
      name = Object.new
      name.define_singleton_method(:to_str) do
        GC.start
        'Missing'
      end

      -> { mod.private_constant(:First, name, :Last) }.should raise_error(NameError) { |error|
                   error.name.should == :Missing
                 }
      -> { mod::First }.should raise_error(NameError)
      mod::Last.should == :last
      mod.send(:remove_const, :First).should be_nil
      mod.const_defined?(:First, false).should be_false
    end
  end

  describe '#const_defined?' do
    it 'warns for a deprecated intermediate namespace but not the final entry' do
      root = Module.new
      nested = Module.new
      nested.const_set(:Leaf, nil)
      nested.deprecate_constant(:Leaf)
      root.const_set(:Nested, nested)
      root.deprecate_constant(:Nested)

      -> { root.const_defined?(:Nested).should be_true }.should_not complain
      -> { nested.const_defined?(:Leaf).should be_true }.should_not complain
      -> { root.const_defined?('Nested::Leaf').should be_true }.should complain(/constant .+::Nested is deprecated/)
    end
  end

  it 'warns once when compiled lookup reads a deprecated nil constant' do
    mod = Module.new
    mod.const_set(:DeprecatedLookup, nil)
    mod.deprecate_constant(:DeprecatedLookup)
    mod.define_singleton_method(:const_missing) { |_| raise 'unexpected const_missing' }

    -> { mod::DeprecatedLookup.should be_nil }.should complain(
                 /\A[^\n]*constant .+::DeprecatedLookup is deprecated\n?\z/,
               )
  end

  describe 'attribute definitions' do
    it 'coerces each name once and installs names in argument order' do
      calls = []
      klass = Class.new
      first = Object.new
      first.define_singleton_method(:to_str) do
        GC.start
        calls << :first
        'first'
      end
      second = Object.new
      second.define_singleton_method(:to_str) do
        GC.start
        klass.instance_methods(false).sort.should == %i[first first=]
        calls << :second
        'second'
      end

      klass.attr_accessor(first, second).should == %i[first first= second second=]
      calls.should == %i[first second]
      obj = klass.new
      obj.first = 10
      obj.second = 20
      [obj.first, obj.second].should == [10, 20]
    end

    it 'returns an empty list when given no names' do
      klass = Class.new
      %i[attr attr_reader attr_writer attr_accessor].each { |method| klass.send(method).should == [] }
    end

    it 'treats a trailing boolean as a name when attr receives more than two arguments' do
      klass = Class.new
      -> { klass.attr(:first, :second, true) }.should raise_error(TypeError)
      klass.instance_methods(false).sort.should == %i[first second]
    end

    it 'keeps the captured ivar across aliases and propagates a frozen write through ensure' do
      klass =
        Class.new do
          attr_accessor :count
          alias tally count
          alias tally= count=
        end
      obj = klass.new
      GC.start
      obj.tally.should be_nil
      obj.method(:tally=).call(42).should == 42
      obj.count.should == 42
      obj.freeze

      events = []
      -> do
        begin
          obj.tally = 43
        ensure
          events << obj.tally
        end
      end.should raise_error(FrozenError)
      events.should == [42]
    end
  end

  describe 'qualified module names' do
    it 'updates nested names when their outer namespace acquires a name' do
      outer = Module.new
      middle = Module.new
      child = Class.new
      outer.const_set(:Middle, middle)
      middle.const_set(:Child, child)
      child.name.should == "#{outer.inspect}::Middle::Child"

      Object.const_set(:QualifiedNameRoot, outer)
      child.name.should == 'QualifiedNameRoot::Middle::Child'
      child.inspect.should == child.name
    ensure
      Object.send(:remove_const, :QualifiedNameRoot) if Object.const_defined?(:QualifiedNameRoot, false)
    end

    it 'keeps the namespace chain alive through its leaf' do
      outer = Module.new
      child = Class.new
      outer.const_set(:Child, child)
      expected = "#{outer.inspect}::Child"
      outer = nil
      GC.start

      child.name.should == expected
    end

    it 'names a self-referential constant without creating a circular namespace chain' do
      mod = Module.new
      expected = "#{mod.inspect}::Self"
      mod.const_set(:Self, mod)
      mod.name.should == expected
      mod.inspect.should == expected

      ConstantAssignmentScope.const_set(:QualifiedAlias, mod)
      mod.name.should == 'ConstantAssignmentScope::QualifiedAlias'
    ensure
      if ConstantAssignmentScope.const_defined?(:QualifiedAlias, false)
        ConstantAssignmentScope.send(:remove_const, :QualifiedAlias)
      end
    end
  end

  describe 'constant assignment' do
    it 'names anonymous classes on their first assignment' do
      klass = Class.new
      singleton = klass.singleton_class
      nested_singleton = singleton.singleton_class
      ConstantAssignmentScope.const_set(:Original, klass).should equal(klass)
      ConstantAssignmentScope::Alias = klass

      klass.name.should == 'ConstantAssignmentScope::Original'
      singleton.inspect.should == '#<Class:ConstantAssignmentScope::Original>'
      singleton.name.should be_nil
      nested_singleton.inspect.should == '#<Class:#<Class:ConstantAssignmentScope::Original>>'
      ConstantAssignmentScope::Alias.should equal(klass)
    end

    it 'propagates errors from compiled and reflective assignment' do
      target = Module.new.freeze
      events = []
      -> do
        begin
          target::Rejected = :new
        ensure
          events << :ensure
        end
      end.should raise_error(FrozenError) { |error| error.receiver.should equal(target) }
      -> { target.const_set(:Rejected, :new) }.should raise_error(FrozenError)
      -> { target.const_set(:invalid, :new) }.should raise_error(NameError)
      events.should == [:ensure]
      target.const_defined?(:Rejected, false).should be_false

      invalid_namespace = Object.new
      -> { invalid_namespace::Rejected = :new }.should raise_error(TypeError)
    end

    it 'preserves constant visibility and deprecation on reassignment' do
      mod = Module.new
      mod.const_set(:Flagged, :old)
      mod.private_constant(:Flagged)
      mod.deprecate_constant(:Flagged)
      verbose, $VERBOSE = $VERBOSE, nil
      mod::Flagged = :new
      $VERBOSE = verbose

      -> { mod::Flagged }.should raise_error(NameError)
      removed = nil
      -> { removed = mod.send(:remove_const, :Flagged) }.should complain(/constant .+::Flagged is deprecated/)
      removed.should == :new
    end
  end

  describe '#class_variables' do
    it 'lists the receiver first and preserves prepend chain order when requested' do
      parent = Class.new
      parent.class_variable_set(:@@parent, 1)
      receiver = Class.new(parent)
      receiver.class_variable_set(:@@own, 2)
      mixin = Module.new
      mixin.class_variable_set(:@@mixin, 3)
      receiver.prepend(mixin)

      receiver.class_variables.should == %i[@@own @@mixin @@parent]
      receiver.class_variables(false).should == [:@@own]
      receiver.class_variables(nil).should == [:@@own]
      receiver.class_variables(true).should == %i[@@own @@mixin @@parent]
      receiver.class_variables(:truthy).should == receiver.class_variables(true)
    end

    it 'lists a shared name at its first occurrence across distinct modules' do
      first = Module.new
      first.class_variable_set(:@@shared, 1)
      first.class_variable_set(:@@first, 1)
      second = Module.new
      second.class_variable_set(:@@shared, 2)
      second.class_variable_set(:@@second, 2)
      receiver =
        Class.new do
          include first
          include second
        end

      receiver.class_variables(true).should == %i[@@shared @@second @@first]
    end
  end

  describe '#const_get' do
    it 'returns a constant by name' do
      Object.const_get(:M3).should == M3
      M3.const_get('A').should == M3::A
    end

    it 'raises a NameError if no constant is defined' do
      -> { M1.const_get(:NameNotDefined) }.should raise_error(NameError)
    end
  end

  describe '#name' do
    it 'returns the fully-qualified name' do
      M3::M3A.name.should == 'M3::M3A'
    end
  end

  describe '#constants' do
    it 'keeps copied entries alive and forwards changes through included modules' do
      mod = Module.new
      including_class = Class.new { include mod }
      names = 80.times.map { |index| :"Value#{index}" }
      names.each_with_index { |name, index| mod.const_set(name, String.new("value-#{index}")) }

      copy = mod.dup
      copy.constants(false).should == mod.constants(false)
      names.drop(8).each { |name| mod.send(:remove_const, name) }
      mod.send(:remove_const, names.first)
      mod.const_set(names.first, nil)

      GC.start
      including_class.constants.sort.should == names.take(8).sort
      including_class.const_defined?(names.first).should be_true
      including_class.const_get(names.first).should be_nil
      names.each_with_index { |name, index| copy.const_get(name, false).should == "value-#{index}" }
    end

    it 'returns an array of constant names' do
      M3.constants.sort.should == %i[A M3A]
    end

    it 'includes inherited constants up to Object when requested' do
      mixin = Module.new
      mixin.const_set(:FromMixin, nil)
      parent = Class.new
      parent.const_set(:FromParent, nil)
      child = Class.new(parent) { include mixin }
      child.const_set(:FromChild, nil)

      child.constants.sort.should == %i[FromChild FromMixin FromParent]
      child.constants(false).should == [:FromChild]
      Object.constants(false).should include(:String)
    end
  end

  describe '.nesting' do
    it 'uses the lexical scope of the caller from innermost to outermost' do
      M3::A.lexical_nesting.should == [M3::A, M3]
      Module.nesting.should == []
    end
  end

  describe '#instance_methods' do
    it 'lists repeated names once and uses the visibility of the effective method' do
      parent =
        Class.new do
          def reflected_hidden = nil
          def reflected_removed = nil
          def reflected_shared = nil
        end
      mixin = Module.new { def reflected_shared = nil }
      child =
        Class.new(parent) do
          include mixin
          private :reflected_hidden
          undef_method :reflected_removed
        end

      child.instance_methods.grep(/^reflected_/).should == [:reflected_shared]
      child.private_instance_methods.grep(/^reflected_/).should == [:reflected_hidden]
      child.instance_methods(false).grep(/^reflected_/).should == []
      child.private_instance_methods(false).grep(/^reflected_/).should == [:reflected_hidden]
    end
  end

  describe '#private_methods' do
    it 'optionally includes inherited private methods' do
      mod =
        Module.new do
          private

          def m_mod = :m
        end
      klass =
        Class.new do
          include mod

          private

          def m_klass = :k
        end
      klass.new.private_methods.grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.private_methods(true).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.private_methods(1).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.private_methods(false).grep(/^m_/).sort.should == %i[m_klass]
      klass.new.private_methods(nil).grep(/^m_/).sort.should == %i[m_klass]
    end
  end

  describe '#protected_methods' do
    it 'optionally includes inherited protected methods' do
      mod =
        Module.new do
          protected

          def m_mod = :m
        end
      klass =
        Class.new do
          include mod

          protected

          def m_klass = :k
        end
      klass.new.protected_methods.grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.protected_methods(true).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.protected_methods(1).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.protected_methods(false).grep(/^m_/).sort.should == %i[m_klass]
      klass.new.protected_methods(nil).grep(/^m_/).sort.should == %i[m_klass]
    end
  end

  describe '#public_methods' do
    it 'optionally includes inherited public methods' do
      mod = Module.new { def m_mod = :m }
      klass =
        Class.new do
          include mod
          def m_klass = :k
        end
      klass.new.public_methods.grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.public_methods(true).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.public_methods(1).grep(/^m_/).sort.should == %i[m_klass m_mod]
      klass.new.public_methods(false).grep(/^m_/).sort.should == %i[m_klass]
      klass.new.public_methods(nil).grep(/^m_/).sort.should == %i[m_klass]
    end
  end

  describe 'Constant write semantics with Module.new block' do
    it 'resolves constants in method defaults' do
      mod =
        Module.new do
          CONST = 1
          def self.foo(arg = CONST)
            arg
          end
        end
      mod.foo.should == 1
    end
  end

  describe 'include' do
    it 'raises a TypeError if arg is not a module' do
      -> do
        module M6
          include 'string'
        end
      end.should raise_error(TypeError, 'wrong argument type String (expected Module)')
    end
  end
end

describe 'Module#method_defined?' do
  it 'can restrict lookup to the receiver and excludes private methods' do
    parent = Class.new { def inherited_example = true }
    child =
      Class.new(parent) do
        protected

        def local_example = true

        private

        def hidden_example = true
      end
    child.method_defined?(:inherited_example).should == true
    child.method_defined?(:inherited_example, false).should == false
    child.method_defined?('local_example', false).should == true
    child.method_defined?(:hidden_example).should == false
    child.public_method_defined?(:inherited_example).should == true
    child.public_method_defined?(:inherited_example, false).should == false
    child.public_method_defined?(:local_example).should == false
    child.protected_method_defined?(:local_example, false).should == true
    child.private_method_defined?(:hidden_example, false).should == true
  end
end

describe 'Module alias lookup' do
  it 'warns when an alias uses the fallback to Object' do
    mod = Module.new
    operation = -> { mod.alias_method(:description, :to_s) }
    ruby_version_is ''...'4.1' do
      operation.call
    end
    ruby_version_is '4.1' do
      operation.should complain(/fallback to Object for alias of 'to_s'/)
    end
    mod.method_defined?(:description).should == true
  end

  it 'warns when aliasing a method from a prepended module' do
    mixin = Module.new { def greeting = :hi }
    klass = Class.new { prepend mixin }
    operation = -> { klass.alias_method(:hello, :greeting) }
    ruby_version_is ''...'4.1' do
      operation.call
    end
    ruby_version_is '4.1' do
      operation.should complain(/defined in a prepended module/)
    end
    klass.new.hello.should == :hi
  end
end
