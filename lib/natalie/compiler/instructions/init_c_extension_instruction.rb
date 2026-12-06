require_relative './base_instruction'

module Natalie
  class Compiler
    class InitCExtensionInstruction < BaseInstruction
      def initialize(initializer, dependencies)
        super()
        @initializer = initializer
        @dependencies = dependencies
      end

      def to_s
        "init_c_extension #{@initializer}"
      end

      def generate_llvm(transform)
        transform.init_c_extension(@initializer, @dependencies)
      end
    end
  end
end
