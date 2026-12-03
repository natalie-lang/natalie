require_relative './base_instruction'

module Natalie
  class Compiler
    class PushIntInstruction < BaseInstruction
      # The signed 63-bit payload and low tag bit match Value::from_fixnum.
      FIXNUM_MIN = -(1 << 62)
      FIXNUM_MAX = (1 << 62) - 1

      def initialize(int)
        @int = int
      end

      attr_reader :int

      def to_s
        "push_int #{@int}"
      end

      def generate_llvm(transform)
        if @int >= FIXNUM_MIN && @int <= FIXNUM_MAX
          transform.push(((@int << 1) | 1).to_s)
        else
          transform.push_call("call i64 @nat_llvm_integer(ptr #{transform.string(@int.to_s)})")
        end
      end
    end
  end
end
