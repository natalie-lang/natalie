require_relative './base_instruction'

module Natalie
  class Compiler
    class DefineMethodInstruction < BaseInstruction
      def initialize(name:, source_range:, arity:, parameters: [])
        @name = name
        @source_range = source_range
        @arity = arity
        @parameters = parameters

        # source location info
        @file, _, @line = source_range
      end

      def has_body?
        true
      end

      attr_reader :name, :arity, :file, :line, :parameters

      def to_s
        "define_method #{@name}"
      end

      def generate_llvm(transform)
        klass = transform.pop
        body = transform.fetch_block_of_instructions(expected_label: :define_method)
        fn = transform.function(body, scope: env, debug_name: @name.to_s, source_location: [@file, @line])
        transform.checked_call(
          'nat_llvm_install_method_checked_range',
          "ptr %env, i64 #{klass}, ptr #{transform.string(@name.to_s)}, ptr #{fn}, i32 #{@arity}, ptr #{transform.source_range(@source_range)}, ptr #{transform.parameter_table(@parameters)}",
        )
      end
    end
  end
end
