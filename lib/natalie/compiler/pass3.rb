require_relative './base_pass'
require_relative './env_builder'

module Natalie
  class Compiler
    # Mark sends that can receive a `break` from a literal block. You can debug this pass with the `-d p3` CLI flag.
    class Pass3 < BasePass
      def initialize(instructions, **)
        super()
        @instructions = instructions
        @break_stack = []
      end

      def transform
        @instructions.walk do |instruction|
          method = "transform_#{instruction.class.label}"
          method << "_#{instruction.matching_label}" if instruction.matching_label
          @env = instruction.env
          send(method, instruction) if respond_to?(method, true)
        end

        @instructions
      end

      private

      def transform_break(_)
        env = @env
        env = env[:outer] while env[:hoist] && env[:type] != :while
        raise 'unexpected env for break' unless %i[define_block while].include?(env.fetch(:type))
        env[:has_break] = true
      end

      def transform_create_lambda(_)
        @break_stack.pop
      end

      def transform_end_define_block(_)
        @break_stack << @env[:has_break]
      end

      def transform_send(instruction)
        return unless instruction.literal_block?
        instruction.catches_break = !!@break_stack.pop
      end
      alias transform_super transform_send

      class << self
        def debug_instructions(instructions)
          instructions.each_with_index { |instruction, index| puts "#{index} #{instruction}" }
        end
      end
    end
  end
end
