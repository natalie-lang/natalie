require_relative './base_instruction'

module Natalie
  class Compiler
    class IsBindingInstruction < BaseInstruction
      def to_s = 'is_binding'

      def generate_llvm(transform)
        condition = transform.value("call i1 @nat_llvm_is_binding(i64 #{transform.pop})")
        transform.push(transform.value("select i1 #{condition}, i64 20, i64 0"))
      end
    end

    # Compile the literal once. Local names are resolved against the binding
    # at invocation, since the same call site can see unrelated frame layouts.
    class BindingEvalInstruction < BaseInstruction
      def initialize(file, locals)
        @file = file
        @locals = locals
      end

      def has_body? = true
      def to_s = "binding_eval #{@file}"

      def generate_llvm(transform)
        body = transform.fetch_block_of_instructions(expected_label: :binding_eval)
        fn = transform.function(body, scope: env, debug_name: '<eval>', source_location: [@file, 1])
        transform.push_checked_call(
          'nat_llvm_binding_eval',
          "ptr %env, i64 #{transform.pop}, ptr #{fn}, ptr #{transform.string(@locals.join("\n"))}",
        )
      end
    end
  end
end
