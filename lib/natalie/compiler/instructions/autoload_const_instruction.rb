require_relative './base_instruction'

module Natalie
  class Compiler
    class AutoloadConstInstruction < BaseInstruction
      def initialize(name:, path:)
        @name = name
        @path = path
      end

      def has_body?
        true
      end

      def to_s
        "autoload_const #{@name}, #{@path.inspect}"
      end

      def generate_llvm(transform)
        body = transform.fetch_block_of_instructions(expected_label: :autoload_const)
        fn = transform.function(body, scope: env)
        transform.push_checked_call(
          'nat_llvm_autoload_checked',
          "ptr %env, i64 %self, ptr #{transform.string(@name.to_s)}, ptr #{transform.file_path(@path)}, ptr #{fn}",
        )
      end
    end
  end
end
