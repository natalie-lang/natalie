# frozen_string_literal: true

require_relative './base_instruction'

module Natalie
  class Compiler
    class VariableGetInstruction < BaseInstruction
      def initialize(name, default_to_nil: false)
        @name = name.to_sym
        @default_to_nil = default_to_nil
      end

      attr_reader :name, :default_to_nil

      attr_accessor :meta

      def to_s
        s = "variable_get #{@name}"
        s << ' (default_to_nil)' if @default_to_nil
        s
      end

      def generate_llvm(transform)
        if meta[:binding_local]
          depth, index = transform.variable_address(self)
          transform.push_checked_call(
            'nat_llvm_eval_read',
            "ptr %env, i64 %self, ptr #{transform.string(name.to_s)}, i64 #{depth}, i64 #{index}",
          )
          return
        end
        if (local = transform.local_variable_slot(self))
          # A later assignment can replace the local's root while this
          # operand is still in use, e.g. [x, x = nil, GC.start].
          transform.push_call("load i64, ptr #{local.first}")
          return
        end
        depth, index = transform.variable_address(self)
        transform.push_call("call i64 @nat_llvm_var_get(ptr %env, i64 #{depth}, i64 #{index})")
      end
    end
  end
end
