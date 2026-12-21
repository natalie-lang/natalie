require_relative './base_instruction'

module Natalie
  class Compiler
    class InstanceVariableGetInstruction < BaseInstruction
      def initialize(name)
        @name = name.to_sym
      end

      attr_reader :name

      def to_s
        "instance_variable_get #{@name}"
      end

      def generate_llvm(transform)
        transform.push_checked_call(
          'nat_llvm_ivar_get_cached_symbol_checked',
          "ptr %env, i64 %self, i64 #{transform.symbol_value(@name)}, ptr #{transform.ivar_read_cache}",
        )
      end
    end
  end
end
