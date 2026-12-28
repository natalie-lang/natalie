require_relative './base_instruction'

module Natalie
  class Compiler
    class DefineBlockInstruction < BaseInstruction
      def initialize(arity:, source_range:, implicit_parameters: [], for_lambda: false, parameters: [])
        @implicit_parameters = implicit_parameters
        @source_range = source_range
        @arity = arity
        @for_lambda = for_lambda
        @parameters = parameters
        @file, _, @line = source_range
      end

      def has_body?
        true
      end

      def for_lambda? = !!@for_lambda

      attr_reader :arity, :parameters, :implicit_parameters
      attr_accessor :has_redo

      def to_s
        s = 'define_block'
        s << ' (for_lambda)' if for_lambda?
        s
      end

      def generate_llvm(transform)
        body = transform.fetch_block_of_instructions(expected_label: :define_block)
        range = transform.source_range(@source_range)
        restart = transform.jump_token([:redo, env.object_id]) if @has_redo
        fn =
          transform.function(
            body,
            scope: env,
            next_point: "ptrtoint (ptr #{range} to i64)",
            block_redo_point: restart,
            debug_name: '<block>',
            source_location: [@file, @line],
          )
        transform.push_call(
          "call i64 @nat_llvm_block_checked_range(ptr %env, i64 %self, ptr #{fn}, i32 #{@arity}, ptr #{range}, ptr #{transform.parameter_table(@parameters)})",
        )
      end
    end
  end
end
