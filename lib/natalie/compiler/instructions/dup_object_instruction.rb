require_relative './base_instruction'

module Natalie
  class Compiler
    class DupObjectInstruction < BaseInstruction
      def to_s
        'dup_object'
      end

      def generate_llvm(transform)
        transform.push_checked_call('nat_llvm_dup_object_checked', "ptr %env, i64 #{transform.peek}")
      end
    end
  end
end
