require_relative './base_instruction'

module Natalie
  class Compiler
    class CreateLambdaInstruction < BaseInstruction
      def initialize(file:, line:)
        super()

        # source location info
        @file = file
        @line = line
      end

      def to_s
        'create_lambda'
      end

      attr_reader :file, :line

      def generate_llvm(transform)
        transform.set_location(@file, @line)
        transform.push_call("call i64 @nat_llvm_lambda(ptr %env, i64 #{transform.pop})")
      end
    end
  end
end
