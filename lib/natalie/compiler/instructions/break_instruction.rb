require_relative './base_instruction'

module Natalie
  class Compiler
    class BreakInstruction < BaseInstruction
      def to_s
        'break'
      end

      def generate_llvm(transform)
        transform.exit_with('nat_llvm_block_break_checked', "ptr %env, i64 #{transform.pop}")
      end
    end
  end
end
