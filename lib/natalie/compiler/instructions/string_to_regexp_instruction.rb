require_relative './base_instruction'
require_relative '../regexp_encoding'

module Natalie
  class Compiler
    class StringToRegexpInstruction < BaseInstruction
      include RegexpEncoding

      def initialize(options:, encoding: nil)
        @options = options || 0
        @encoding = encoding
      end

      def to_s
        str = "string_to_regexp (options=#{@options})"
        str += " (#{@encoding.name})" if @encoding
        str
      end

      def generate_llvm(transform)
        encoding_flag =
          case @encoding
          when Encoding::EUC_JP
            1
          when Encoding::UTF_8
            2
          else
            0
          end
        transform.push_checked_call(
          'nat_llvm_string_regexp_checked',
          "ptr %env, i64 #{transform.pop}, i32 #{@options}, i32 #{encoding_flag}",
        )
      end
    end
  end
end
