require_relative './base_instruction'

module Natalie
  class Compiler
    class GlobalVariableGetInstruction < BaseInstruction
      def initialize(name)
        @name = name.to_sym
      end

      attr_reader :name

      def to_s
        "global_variable_get #{@name}"
      end

      def generate_llvm(transform)
        transform.push_checked_call('nat_llvm_global_get_checked', "ptr %env, ptr #{transform.string(@name.to_s)}")
      end
    end
  end
end
