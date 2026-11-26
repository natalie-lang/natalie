require_relative './base_instruction'

module Natalie
  class Compiler
    # `Primitive.name(*args)` in core prelude files calls the Rust function
    # `nat_rust_primitive_name` directly, without defining a Ruby method.
    class RustPrimitiveInstruction < BaseInstruction
      def initialize(name, argc:)
        super()
        @name = name
        @argc = argc
      end

      attr_reader :name, :argc

      def to_s
        "rust_primitive #{@name} (#{@argc})"
      end

      def generate_llvm(transform)
        args = transform.pop(@argc)
        transform.push_checked_call(
          'nat_llvm_rust_primitive_checked',
          "ptr %env, i64 %self, ptr #{transform.rust_primitive(@name)}, ptr #{transform.argument_array(args)}, i64 #{@argc}",
        )
      end

      def generate(_transform)
        raise CompileError, "Primitive.#{@name} is only supported by the LLVM backend"
      end
    end
  end
end
