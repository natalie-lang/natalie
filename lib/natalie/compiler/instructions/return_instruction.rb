require_relative './base_instruction'

module Natalie
  class Compiler
    class ReturnInstruction < BaseInstruction
      def to_s
        'return'
      end

      def generate_llvm(transform)
        transform.ruby_return(transform.pop)
      end
    end
  end
end
