require_relative './base_instruction'

module Natalie
  class Compiler
    class WhileInstruction < BaseInstruction
      def initialize(pre:)
        @pre = pre
      end

      attr_reader :pre

      def to_s
        s = 'while'
        s << ' (post)' unless pre
        s
      end

      def has_body?
        true
      end

      def generate_llvm(transform)
        condition = transform.fetch_block_of_instructions(until_instruction: WhileBodyInstruction)
        body = transform.fetch_block_of_instructions(expected_label: :while)
        baseline = transform.stack.dup
        if transform.shared_local_regions?(condition) || transform.shared_local_regions?(body)
          return generate_checked_loop(transform, condition, body, baseline)
        end

        test, run, done = %w[while_test while_body while_end].map { |s| transform.name(s) }
        result = transform.slot('loop_result')
        # A nested loop can execute more than once in the same activation.
        transform.emit "store volatile i64 4, ptr #{result}"
        transform.emit "br label %#{@pre ? test : run}"
        transform.with_loop(next: test, redo: run, break: done, result:) do
          transform.emit "#{test}:"
          transform.checked_call('nat_llvm_loop_checkpoint', 'ptr %env')
          transform.transform(condition)
          predicate = transform.truthy(transform.pop)
          transform.emit "br i1 #{predicate}, label %#{run}, label %#{done}"
          transform.emit "#{run}:"
          transform.stack.replace(baseline)
          transform.transform(body)
          transform.emit "br label %#{test}"
        end
        transform.emit "#{done}:"
        transform.stack.replace(baseline)
        transform.push(transform.value("load volatile i64, ptr #{result}"))
      end

      private

      # A jump from a callback must unwind through that callback first.
      def generate_checked_loop(transform, condition, body, baseline)
        points = %i[break next redo].to_h { |kind| [kind, transform.jump_token([:loop, env.object_id, kind])] }
        condition_fn = body_fn = nil
        transform.with_loop(points) do
          condition_fn, = transform.region(condition, baseline)
          body_fn, = transform.region(body, baseline)
        end
        frame = transform.argument_array(baseline)
        result = transform.slot('loop_result')
        value = transform.slot('loop_value')
        branch = transform.slot('loop_branch')
        test, run, check, finish, done =
          %w[while_test while_body while_check while_break while_end].map { |s| transform.name(s) }
        transform.emit "br label %#{@pre ? test : run}"
        [[test, condition_fn, check], [run, body_fn, test]].each do |label, fn, normal|
          transform.emit "#{label}:"
          status =
            transform.value(
              "call i32 @nat_llvm_loop_step_checked(ptr %env, i64 %self, ptr #{transform.function_args}, ptr #{transform.function_block}, ptr #{fn}, ptr #{frame}, ptr #{transform.function_exception}, ptr #{branch}, i64 #{points.fetch(:break)}, i64 #{points.fetch(:next)}, i64 #{points.fetch(:redo)}, ptr #{value})",
            )
          transform.check_outcome(status, value)
          target = transform.value("load i64, ptr #{branch}")
          transform.emit "switch i64 #{target}, label %#{normal} [ i64 1, label %#{finish} i64 2, label %#{test} i64 3, label %#{run} ]"
        end
        transform.emit "#{check}:"
        condition_value = transform.truthy(transform.value("load volatile i64, ptr #{value}"))
        transform.emit "br i1 #{condition_value}, label %#{run}, label %#{done}"
        transform.emit "#{finish}:"
        exit_value = transform.value("load volatile i64, ptr #{value}")
        transform.emit "store volatile i64 #{exit_value}, ptr #{result}"
        transform.emit "br label %#{done}"
        transform.emit "#{done}:"
        transform.stack.replace(baseline)
        transform.push(transform.value("load volatile i64, ptr #{result}"))
      end
    end
  end
end
