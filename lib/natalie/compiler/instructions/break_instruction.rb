require_relative './base_instruction'

module Natalie
  class Compiler
    class BreakInstruction < BaseInstruction
      def initialize(type: :break)
        super()
        raise 'bad type' unless %i[break return].include?(type)
        @type = type
      end

      def to_s
        s = 'break'
        s << " #{@break_point}" if @break_point
        s << ' (return)' if @type == :return
        s
      end

      attr_accessor :break_point

      def generate_llvm(transform)
        transform.jump(transform.pop, transform.break_point(@break_point), return_jump: @type == :return)
      end
    end
  end
end
