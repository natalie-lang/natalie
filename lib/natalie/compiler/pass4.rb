require_relative './base_pass'
require_relative './env_builder'

module Natalie
  class Compiler
    # Set up scoped jumps across blocks and ensure handlers.
    # You can debug this pass with the `-d p4` CLI flag.
    class Pass4 < BasePass
      def initialize(instructions, **)
        super()
        @instructions = instructions
      end

      def transform
        @instructions.walk do |instruction|
          method = "transform_#{instruction.class.label}"
          method << "_#{instruction.matching_label}" if instruction.matching_label
          @env = instruction.env
          send(method, instruction) if respond_to?(method, true)
        end
      end

      private

      def transform_redo(instruction)
        return if instruction.in_loop?

        scope = @env
        scope = scope[:outer] while scope[:hoist]
        scope[:has_redo] = true if scope[:type] == :define_block
      end

      def transform_end_define_block(instruction)
        instruction.matching_instruction.has_redo = @env[:has_redo]
      end

      class << self
        def debug_instructions(instructions)
          instructions.each_with_index { |instruction, index| puts "#{index} #{instruction}" }
        end
      end
    end
  end
end
