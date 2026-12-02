require_relative './base_instruction'

module Natalie
  class Compiler
    class UndefineMethodInstruction < BaseInstruction
      def to_s
        'undefine_method'
      end

      def generate_llvm(transform)
        transform.checked_call('nat_llvm_undef_method_checked', "ptr %env, i64 %self, i64 #{transform.pop}")
      end
    end
  end
end
