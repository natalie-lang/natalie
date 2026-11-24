require_relative '../support/runtime_test_helper'

class RuntimeControlFlowTest < Minitest::Test
  include RuntimeTestHelper

  def test_checked_argument_lookup_rejects_overflow_into_a_caller_frame
    assert_program(<<~RUBY, "[:nested, false, nil]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class ArgumentLookup
        __bind_static_method__ :check, :LlvmFixture_argument_lookup, 1
      end
      def call_lookup(caller_argument)
        ArgumentLookup.check(:nested)
      end
      p call_lookup(:outer)
    RUBY
  end

  def test_native_catch_and_throw_return_checked_exits
    assert_program(<<~RUBY, "[true, true, [:throw, :catch]]\n[UncaughtThrowError, :missing, true]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      payload = Object.new
      returned = []
      direct = Kernel.catch(:target) do
        value = DispatchProbe.checked_throw(Kernel, :throw, :target, payload)
        returned << :throw
        value
      end
      nested = Kernel.catch(:target) do
        value = DispatchProbe.checked_throw(Kernel, :catch, :inner) { Kernel.throw(:target, payload) }
        returned << :catch
        value
      end
      p [direct.equal?(payload), nested.equal?(payload), returned]

      uncaught = DispatchProbe.checked_throw(Kernel, :throw, :missing, payload)
      p [uncaught.class, uncaught.tag, uncaught.value.equal?(payload)]
    RUBY
  end

  def test_native_tap_and_loop_return_checked_block_exits
    assert_program(<<~RUBY, "[[:checked, :tap], [:checked, :loop], [:checked, :result], [:checked, :enum_for]]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      receiver = Object.new
      def receiver.enum_for(*)
        throw :target, :enum_for
      end
      stop = Class.new(StopIteration) do
        def result
          throw :target, :result
        end
      end
      probe = -> (method, &block) do
        catch(:target) do
          [:checked, DispatchProbe.checked_throw(receiver, method, &block)]
        end
      end
      p [
        probe.call(:tap) { throw :target, :tap },
        probe.call(:loop) { throw :target, :loop },
        probe.call(:loop) { raise stop },
        probe.call(:loop),
      ]
    RUBY
  end
end
