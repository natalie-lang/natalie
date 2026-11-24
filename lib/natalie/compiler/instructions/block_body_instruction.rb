require_relative './base_instruction'

module Natalie
  class Compiler
    class BlockBodyInstruction < BaseInstruction
      def initialize(module_eval_string: false)
        @module_eval_string = module_eval_string
      end

      def to_s = 'block_body'

      def generate_llvm(transform)
        transform.emit('call void @nat_llvm_module_eval_string_scope(ptr %env, i64 %self)') if @module_eval_string
        transform.start_block_body
      end
    end
  end
end
