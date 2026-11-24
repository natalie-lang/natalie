require_relative './base_instruction'

module Natalie
  class Compiler
    class WithSingletonInstruction < BaseInstruction
      def has_body?
        true
      end

      def to_s
        'with_singleton'
      end

      def generate_llvm(transform)
        body = transform.fetch_block_of_instructions(expected_label: :with_singleton)
        fn = transform.function(body, scope: env, checked: true)
        transform.push_checked_call('nat_llvm_with_singleton_checked', "ptr %env, i64 #{transform.pop}, ptr #{fn}")
      end
    end
  end
end
