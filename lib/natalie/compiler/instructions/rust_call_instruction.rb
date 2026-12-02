require_relative './base_instruction'

module Natalie
  class Compiler
    # `__rust_call__('nat_rust_name', *args)` calls an exported Rust function
    # directly. Like the other native macros, it needs `require
    # 'natalie/inline'` and defines no Ruby method.
    class RustCallInstruction < BaseInstruction
      def initialize(function, argc:)
        super()
        @function = function
        @argc = argc
      end

      attr_reader :function, :argc

      def to_s
        "rust_call #{@function} (#{@argc})"
      end

      def generate_llvm(transform)
        args = transform.pop(@argc)
        transform.push_checked_call(
          'nat_llvm_rust_call_checked',
          "ptr %env, i64 %self, ptr #{transform.rust_function(@function)}, ptr #{transform.argument_array(args)}, i64 #{@argc}",
        )
      end

      def generate(_transform)
        raise CompileError, '__rust_call__ is only supported by the LLVM backend'
      end
    end
  end
end
