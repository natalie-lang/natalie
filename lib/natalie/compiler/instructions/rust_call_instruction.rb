require_relative './base_instruction'

module Natalie
  class Compiler
    # `rust_call!('nat_rust_name', ...)` calls an exported Rust function
    # directly without defining a Ruby method.
    class RustCallInstruction < BaseInstruction
      def initialize(function, argc:, forward: false)
        super()
        @function = function
        @argc = argc
        @forward = forward
      end

      attr_reader :function, :argc

      def to_s
        "rust_call #{@function} (#{@argc})"
      end

      def generate_llvm(transform)
        args = transform.pop(@argc)
        operands =
          "ptr %env, i64 %self, ptr #{transform.rust_function(@function)}, ptr #{transform.argument_array(args)}, i64 #{@argc}"
        if @forward
          transform.push_checked_call('nat_llvm_rust_call_forward_checked', "#{operands}, ptr %args")
        else
          transform.push_checked_call('nat_llvm_rust_call_checked', operands)
        end
      end

      def generate(_transform)
        raise CompileError, 'rust_call! is only supported by the LLVM backend'
      end
    end
  end
end
