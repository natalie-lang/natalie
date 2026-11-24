require_relative './base_instruction'

module Natalie
  class Compiler
    class HashMergeInstruction < BaseInstruction
      def to_s
        'hash_merge'
      end

      def generate_llvm(transform)
        other = transform.pop
        payload = transform.slot('outcome')
        status =
          transform.value(
            "call i32 @nat_llvm_hash_merge_checked(ptr %env, i64 #{transform.peek}, i64 #{other}, ptr #{payload})",
          )
        transform.check_outcome(status, payload)
      end
    end
  end
end
