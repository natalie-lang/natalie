require_relative './base_instruction'

module Natalie
  class Compiler
    class RetryInstruction < BaseInstruction
      def initialize(id:)
        @id = id
      end

      def to_s
        'retry'
      end

      def generate_llvm(transform)
        transform.jump('4', transform.break_point([:retry, @id]), return_jump: true)
      end
    end
  end
end
