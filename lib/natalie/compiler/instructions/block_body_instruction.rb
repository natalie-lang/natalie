require_relative './base_instruction'

module Natalie
  class Compiler
    class BlockBodyInstruction < BaseInstruction
      def to_s = 'block_body'

      def generate_llvm(transform)
        transform.start_block_body
      end
    end
  end
end
