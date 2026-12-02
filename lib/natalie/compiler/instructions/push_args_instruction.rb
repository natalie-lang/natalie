require_relative './base_instruction'

module Natalie
  class Compiler
    class PushArgsInstruction < BaseInstruction
      def initialize(for_block:, min_count:, max_count:, autosplat: false, include_keyword_hash: true)
        @for_block = for_block
        @min_count = min_count
        @max_count = max_count
        @autosplat = autosplat
        @include_keyword_hash = include_keyword_hash
      end

      def to_s
        s = "push_args #{@min_count}..#{@max_count}"
        s << ' (for_block)' if @for_block
        s << ' (autosplat)' if @autosplat
        s << ' (include_keyword_hash)' if @include_keyword_hash
        s
      end

      def generate_llvm(transform)
        keywords = @include_keyword_hash ? 1 : 0
        if @for_block
          transform.push_checked_call(
            'nat_llvm_block_args_checked',
            "ptr %env, ptr %args, i64 #{@min_count}, i64 #{@max_count || -1}, i32 #{@autosplat ? 1 : 0}, i32 #{keywords}",
          )
        else
          transform.push_call("call i64 @nat_llvm_args_array(ptr %args, i32 #{keywords})")
        end
      end
    end
  end
end
