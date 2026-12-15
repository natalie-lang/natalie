require_relative './base_instruction'

module Natalie
  class Compiler
    class RedoInstruction < BaseInstruction
      def initialize(in_loop: false)
        @in_loop = in_loop
      end

      def in_loop? = @in_loop

      def to_s
        s = 'redo'
        s << ' (in loop)'
        s
      end

      def generate_llvm(transform)
        if @in_loop
          transform.loop_jump(:redo)
        else
          transform.block_redo
        end
      end
    end
  end
end
