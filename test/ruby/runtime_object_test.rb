require_relative '../support/runtime_test_helper'

class RuntimeObjectTest < Minitest::Test
  include RuntimeTestHelper

  def test_checked_dispatch_returns_exceptions_from_methods_and_method_missing
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
        def fail_checked
          raise $checked_error
        end
        def method_missing(name, *)
          raise $checked_error if name == :unknown_checked
          super
        end
      end
      class Integer
        def fail_checked
          raise $checked_error
        end
      end

      $checked_error = RuntimeError.new('checked method failure')
      receiver = DispatchProbe.new
      p [
        DispatchProbe.checked_exception(receiver, :fail_checked).equal?($checked_error),
        DispatchProbe.checked_exception(receiver, :unknown_checked).equal?($checked_error),
        DispatchProbe.checked_exception(1, :fail_checked).equal?($checked_error),
      ]

      begin
        raise $checked_error
      rescue RuntimeError
        p [
          DispatchProbe.checked_exception(Kernel, :raise).equal?($checked_error),
          DispatchProbe.checked_exception(receiver, :fail, true).equal?($checked_error),
        ]
      end
    RUBY
    assert_program(code, "[true, true, true]\n[true, true]\n")
  end

  def test_object_construction_returns_checked_initializer_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        __bind_static_method__ :catch_cpp, :LlvmFixture_catch_cpp
      end

      $construction_events = []
      class Constructed
        attr_reader :value

        def initialize(value:, error: nil)
          @value = yield value if block_given?
          raise error if error
          false
        ensure
          $construction_events << value
        end
      end

      instance = Constructed.new(value: :ok) { |value| [value] }
      p [instance.class, instance.value]
      p catch(:construction) {
        result = DispatchProbe.checked_throw(Constructed, :new, value: :throw) do |value|
          GC.start
          throw :construction, value
        end
        [:checked, result]
      }
      error = RuntimeError.new('initializer failed')
      p DispatchProbe.checked_throw(Constructed, :new, value: :raise, error: error).equal?(error)
      class NativeInitializer
        __bind_method__ :initialize, :LlvmFixture_throw_cpp
      end
      puts DispatchProbe.catch_cpp { NativeInitializer.new }
      p $construction_events
    RUBY
    assert_program(code, <<~OUTPUT)
      [Constructed, [:ok]]
      [:checked, :throw]
      true
      native failure after cleanup
      [:ok, :throw, :raise]
    OUTPUT
  end

  def test_allocation_hook_exits_before_initialize_and_belongs_to_its_class
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
      end

      $allocation_error = RuntimeError.new('allocation failed')
      $initialized = []
      class NativeAllocation
        __alloc_func__ :LlvmFixture_fail_allocation

        def initialize
          $initialized << self.class
        end
      end

      p %i[allocate new].map { |name| DispatchProbe.checked_exception(NativeAllocation, name).equal?($allocation_error) }
      p $initialized
      duplicate = NativeAllocation.dup
      subclass = Class.new(NativeAllocation)
      duplicate.new
      subclass.new
      p $initialized == [duplicate, subclass]
    RUBY
    assert_program(code, "[true, true]\n[]\ntrue\n")
  end

  def test_method_lookup_reports_the_matching_owner_after_cache_warmup
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :lookup_owner, :LlvmFixture_lookup_method_owner, 2
      end

      mod = Module.new do
        def target
          :body
        end
      end
      klass = Class.new { include mod }
      p DispatchProbe.lookup_owner(klass, :target).equal?(mod)
      klass.send(:private, :target)
      p DispatchProbe.lookup_owner(klass, :target).equal?(klass)
      klass.send(:undef_method, :target)
      p DispatchProbe.lookup_owner(klass, :target)
    RUBY
    assert_program(code, "true\ntrue\nnil\n")
  end

  def test_missing_dispatch_returns_checked_exits_from_probes_and_handlers
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        __bind_static_method__ :checked_exception, :LlvmFixture_checked_exception
      end

      receiver = Object.new
      def receiver.method_missing(name, value:)
        yield [name, value]
      end
      p catch(:target) {
        value = DispatchProbe.checked_throw(receiver, :virtual, value: :keyword) do |pair|
          GC.start
          throw :target, pair
        end
        [:checked, value]
      }
      error = DispatchProbe.checked_exception(Object.new, :unavailable)
      p [error.class, error.name, error.args]

      class NoMissingHandler < BasicObject
        undef_method :method_missing
      end
      fallback = NoMissingHandler.new
      error = DispatchProbe.checked_throw(fallback, :absent, :first, :second)
      p [error.name, error.args, error.receiver.equal?(fallback)]

      class NoMethodError
        DIAGNOSTIC_ERROR = RuntimeError.new('interrupted diagnostic')
        alias original_initialize initialize

        def initialize(*arguments, **keywords)
          case arguments[1]
          when :throw_from_diagnostic
            GC.start
            throw :target, keywords[:receiver]
          when :raise_from_diagnostic
            raise DIAGNOSTIC_ERROR
          end
          original_initialize(*arguments, **keywords)
        end
      end
      target = Object.new
      p catch(:target) {
        [:checked, DispatchProbe.checked_throw(target, :throw_from_diagnostic).equal?(target)]
      }
      p DispatchProbe.checked_exception(fallback, :raise_from_diagnostic).equal?(NoMethodError::DIAGNOSTIC_ERROR)

      class MissingReceiver < BasicObject
        undef_method :method_missing
        def respond_to_missing?(name, *)
          ::Kernel.throw :target, [:heap_probe, name]
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(MissingReceiver.new, :virtual)] }

      class Integer
        def respond_to?(name, include_all = false)
          throw :target, [:immediate_probe, name, include_all] if name == :method_missing
          super
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(1, :virtual)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, [:virtual, :keyword]]
      [NoMethodError, :unavailable, []]
      [:absent, [:first, :second], true]
      [:checked, true]
      true
      [:checked, [:heap_probe, :method_missing]]
      [:checked, [:immediate_probe, :method_missing, true]]
    OUTPUT
  end

  def test_respond_to_hooks_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      receiver = Object.new
      def receiver.respond_to_missing?(name, include_all)
        GC.start
        throw :target, [name, include_all]
      end
      class << receiver
        private
        def hidden
        end
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(receiver, :respond_to?, :hidden, false)] }
      p catch(:target) { [:checked, DispatchProbe.checked_throw(receiver, :respond_to?, :missing, true)] }
      p receiver.respond_to?(:hidden, true)

      leaf = Object.new
      def leaf.respond_to?(name, include_all)
        throw :target, [name, include_all]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw([leaf], :dig, 0, :nested)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, [:hidden, false]]
      [:checked, [:missing, true]]
      true
      [:checked, [:dig, true]]
    OUTPUT
  end

  def test_dynamic_invocation_returns_checked_exits_with_keywords_and_blocks
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end
      class DynamicTarget
        def action(value:)
          GC.start
          yield value
        end
        def respond_to_missing?(name, *)
          name == :virtual || super
        end
        def method_missing(name, *args, **keywords, &block)
          return action(**keywords, &block) if name == :virtual
          super
        end
      end

      receiver = DynamicTarget.new
      cases = [
        [receiver, :send, :action],
        [receiver, :__send__, :action],
        [receiver, :public_send, :action],
        [receiver.method(:action), :call],
        [receiver.method(:virtual), :[]],
        [receiver.method(:action).to_proc, :call],
        [receiver.method(:virtual).to_proc, :call],
        [DynamicTarget.instance_method(:action), :bind_call, receiver],
      ]
      p cases.map { |target, name, *arguments|
        catch(:target) do
          value = DispatchProbe.checked_throw(target, name, *arguments, value: :payload) do |received|
            throw :target, received
          end
          [:checked, value]
        end
      }
    RUBY
    assert_program(code, "[#{Array.new(8, '[:checked, :payload]').join(', ')}]\n")
  end

  def test_reflective_instance_variable_access_preserves_checked_exits_and_order
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      name = Object.new
      def name.to_str
        GC.start
        throw :coercion, :original_exit
      end

      p nil.instance_variable_defined?(name)
      p catch(:coercion) { [:checked, DispatchProbe.checked_throw(nil, :instance_variable_get, name)] }
      receiver = Object.new.freeze
      p catch(:coercion) {
        [:checked, DispatchProbe.checked_throw(receiver, :instance_variable_set, name, :value)]
      }

      receiver = Object.new
      def receiver.inspect
        throw :frozen, :inspection_exit
      end
      receiver.instance_variable_set('@stored', nil)
      p [receiver.instance_variables, receiver.instance_variable_defined?(:@stored)]
      receiver.freeze
      p catch(:frozen) {
        [:checked, DispatchProbe.checked_throw(receiver, :remove_instance_variable, :@stored)]
      }
    RUBY
    assert_program(code, <<~OUTPUT)
      false
      [:checked, :original_exit]
      [:checked, :original_exit]
      [[:@stored], true]
      [:checked, :inspection_exit]
    OUTPUT
  end
end
