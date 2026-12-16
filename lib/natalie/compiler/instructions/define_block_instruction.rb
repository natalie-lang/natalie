require_relative './base_instruction'

module Natalie
  class Compiler
    class DefineBlockInstruction < BaseInstruction
      def initialize(arity:, implicit_parameters: [], for_lambda: false, parameters: [], file: nil, line: nil)
        @implicit_parameters = implicit_parameters
        @arity = arity
        @for_lambda = for_lambda
        @parameters = parameters
        @file = file
        @line = line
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
        point = transform.jump_token([:next, env.object_id])
        restart = transform.jump_token([:redo, env.object_id]) if @has_redo
        fn =
          transform.function(
            body,
            scope: env,
            next_point: point,
            block_redo_point: restart,
            debug_name: '<block>',
            source_location: [@file || transform.source_path, @line || 1],
          )
        transform.push_call(
          "call i64 @nat_llvm_block_checked(ptr %env, i64 %self, ptr #{fn}, i32 #{@arity}, i64 #{point}, ptr #{transform.parameter_table(@parameters)}, ptr #{transform.string(@file || transform.source_path)}, i64 #{@line || 0})",
        )
      end
    end
  end
end
