require_relative './base_instruction'

module Natalie
  class Compiler
    class HashDeleteInstruction < BaseInstruction
      def initialize(name)
        @name = name.to_sym
      end

      def to_s
        "hash_delete #{@name}"
      end

      def generate_llvm(transform)
        transform.push_checked_call(
          'nat_llvm_hash_delete_checked',
          "ptr %env, i64 #{transform.peek}, ptr #{transform.string(@name.to_s)}",
        )
      end
    end
  end
end
