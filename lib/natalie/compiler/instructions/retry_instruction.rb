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
        point = transform.break_point([:retry, @id])
        if transform.checked_region?
          transform.push_checked_call('nat_llvm_retry_checked', "ptr %env, i64 #{point}")
          return
        end
        transform.emit "call void @nat_llvm_jump(ptr %env, i64 4, i32 1, i64 #{point})"
        transform.emit 'unreachable'
        transform.emit "#{transform.name('unreachable')}:"
        transform.push('4')
      end
    end
  end
end
