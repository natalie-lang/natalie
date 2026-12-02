require_relative './base_instruction'

module Natalie
  class Compiler
    class ConstFindInstruction < BaseInstruction
      def initialize(name, strict:, failure_mode: 'ConstMissing', file: nil, line: nil)
        @name = name.to_sym
        @strict = strict
        @failure_mode = failure_mode
        raise 'None not acceptable failure_mode here' if @failure_mode == 'None'

        # source location info
        @file = file
        @line = line
      end

      attr_reader :name, :strict, :file, :line

      def to_s
        s = "const_find #{@name}"
        s << ' (strict)' if @strict
        s
      end

      def generate_llvm(transform)
        transform.set_location(@file, @line)
        namespace = transform.pop
        failure = { 'ConstMissing' => 0, 'Raise' => 1 }.fetch(@failure_mode)
        transform.push_checked_call(
          'nat_llvm_const_checked',
          "ptr %env, i64 #{namespace}, i64 %self, ptr #{transform.string(@name.to_s)}, i32 #{@strict ? 1 : 0}, i32 #{failure}",
        )
      end

      def raise_if_missing!
        @failure_mode = 'Raise'
      end
    end
  end
end
