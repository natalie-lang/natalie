require_relative './base_instruction'

module Natalie
  class Compiler
    class SingletonClassInstruction < BaseInstruction
      def to_s
        'singleton_class'
      end

      def generate_llvm(transform)
        transform.push_checked_call('nat_llvm_singleton_class_checked', "ptr %env, i64 #{transform.pop}")
      end
    end
  end
end
