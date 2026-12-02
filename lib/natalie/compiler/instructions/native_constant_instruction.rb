require_relative './base_instruction'

module Natalie
  class Compiler
    # Defines a constant whose value comes from a C header. The backend
    # compiles a C sidecar that exports the value as `<symbol>` and whether
    # the macro is defined as `<symbol>_defined`; this instruction reads them
    # and sets the constant on self only when it's defined. Expects the
    # constant's name (a Symbol) on the stack.
    class NativeConstantInstruction < BaseInstruction
      def initialize(symbol, unsigned:)
        super()
        @symbol = symbol
        @unsigned = unsigned
      end

      attr_reader :symbol

      def to_s
        "native_constant #{@symbol}"
      end

      def generate_llvm(transform)
        name = transform.pop
        bits = transform.value("load i64, ptr #{transform.external_global(@symbol, 'i64')}")
        defined = transform.value("load i32, ptr #{transform.external_global("#{@symbol}_defined", 'i32')}")
        high = fixnum(transform, transform.value("lshr i64 #{bits}, 32"))
        low = fixnum(transform, transform.value("and i64 #{bits}, 4294967295"))
        flag = fixnum(transform, transform.value("zext i32 #{defined} to i64"))
        unsigned = @unsigned ? 3 : 1
        transform.push_checked_call(
          'nat_llvm_rust_call_checked',
          "ptr %env, i64 %self, ptr #{transform.rust_function('nat_rust_define_native_constant')}, " \
            "ptr #{transform.argument_array([name, high, low, unsigned, flag])}, i64 5",
        )
      end

      def generate(_transform)
        raise CompileError, '__constant__ is only supported by the LLVM backend'
      end

      private

      def fixnum(transform, number)
        shifted = transform.value("shl i64 #{number}, 1")
        transform.value("or i64 #{shifted}, 1")
      end
    end
  end
end
