require_relative './base_instruction'

module Natalie
  class Compiler
    # use:
    # push(block) if block
    # push(receiver)
    # push(*args)
    # push(argc)
    # send(message)
    class SendInstruction < BaseInstruction
      def initialize(
        message,
        receiver_is_self:,
        with_block:,
        file:,
        line:,
        args_array_on_stack: false,
        has_keyword_hash: false,
        forward_args: false,
        variable_call: false,
        literal_block: false
      )
        # the message to send
        @message = message.to_sym
        @variable_call = variable_call

        # implied self, no explicit receiver, e.g. foo vs something.foo
        @receiver_is_self = receiver_is_self

        # the args array is already on the stack and ready;
        # no need to collect individual args
        @args_array_on_stack = args_array_on_stack

        # a block is on the stack
        @with_block = with_block
        @literal_block = literal_block

        # a keyword hash is last in the args
        @has_keyword_hash = has_keyword_hash

        # true when special ... syntax was used
        @forward_args = forward_args

        # source location info
        @file = file
        @line = line
      end

      attr_reader :message,
                  :receiver_is_self,
                  :with_block,
                  :args_array_on_stack,
                  :has_keyword_hash,
                  :forward_args,
                  :file,
                  :line

      def with_block?
        !!@with_block
      end

      def literal_block?
        @literal_block
      end

      attr_writer :catches_break

      def to_s
        s = "send #{@message.inspect}"
        s << ' to self' if @receiver_is_self
        s << ' with block' if @with_block
        s << ' (args_array_on_stack)' if @args_array_on_stack
        s << ' (has_keyword_hash)' if @has_keyword_hash
        s << ' (forward_args)' if @forward_args
        s
      end

      def generate_llvm(transform)
        if @variable_call && transform.binding_eval_scope?(env)
          transform.pop # argument count
          transform.pop # implicit receiver
          transform.push_checked_call(
            'nat_llvm_eval_read',
            "ptr %env, i64 %self, ptr #{transform.string(@message.to_s)}, i64 0, i64 -1",
          )
          return
        end
        setter = @message.to_s.match?(/\w=$|\[\]=$/)
        if @forward_args || @args_array_on_stack
          array = @args_array_on_stack ? transform.pop : 4
          receiver = transform.pop
          block = @with_block ? transform.pop : 4
          transform.push_checked_call(
            'nat_llvm_send_dynamic_checked',
            "ptr %env, i64 %self, i64 #{receiver}, ptr #{transform.string(@message.to_s)}, i64 #{array}, ptr #{@forward_args ? '%args' : 'null'}, i32 #{@receiver_is_self ? 0 : 1}, i32 #{@has_keyword_hash ? 1 : 2}, ptr #{transform.string(@file || transform.source_path)}, i64 #{@line || 1}, i64 #{block}, i32 #{setter ? 1 : 0}, i32 #{@catches_break ? 1 : 0}",
          )
          return
        end
        argc = transform.pop
        raise CompileError, 'LLVM: expected static argument count' unless argc.is_a?(Integer)
        args = transform.pop(argc)
        receiver = transform.pop
        block = @with_block ? transform.pop : 4
        index = INTEGER_OPERATORS.index(@message) if argc == 1 && !@with_block && !@has_keyword_hash
        return ordinary_send(transform, receiver, args, block, setter) unless index

        fast, slow, hit, miss, done = %w[integer send hit miss result].map { |name| transform.name(name) }
        right = args.first
        tags = transform.value("and i64 #{receiver}, #{right}")
        integers = transform.value("trunc i64 #{tags} to i1")
        flags = transform.value('load atomic i32, ptr @nat_llvm_integer_operators acquire, align 4')
        mask = transform.value("and i32 #{flags}, #{1 << index}")
        enabled = transform.value("icmp ne i32 #{mask}, 0")
        # EnvCell.data.references.refinements (layout checked in src/env.rs).
        slot = transform.value('getelementptr i8, ptr %env, i64 56')
        active = transform.value("load ptr, ptr #{slot}, align 8")
        unrefined = transform.value("icmp eq ptr #{active}, null")
        eligible = transform.value("and i1 #{integers}, #{enabled}")
        guarded = transform.value("and i1 #{eligible}, #{unrefined}")
        transform.emit "br i1 #{guarded}, label %#{fast}, label %#{slow}"
        transform.emit "#{fast}:"
        immediate = integer_operation(transform, receiver, right, slow)
        transform.emit "br label %#{hit}"
        transform.emit "#{hit}:"
        transform.emit "br label %#{done}"
        transform.emit "#{slow}:"
        ordinary_send(transform, receiver, args, block, setter)
        fallback = transform.pop
        transform.emit "br label %#{miss}"
        transform.emit "#{miss}:"
        transform.emit "br label %#{done}"
        transform.emit "#{done}:"
        # The slow call's outcome already roots its result. Fast results are immediate.
        transform.push(transform.value("phi i64 [ #{immediate}, %#{hit} ], [ #{fallback}, %#{miss} ]"))
      end

      def to_method_defined_instruction
        MethodDefinedInstruction.new(
          message,
          receiver_is_self: @receiver_is_self,
          with_block: @with_block,
          args_array_on_stack: @args_array_on_stack,
          has_keyword_hash: @has_keyword_hash,
        )
      end

      private

      # Bit indices in integer_methods.rs. The runtime validates both !=
      # and its dependency on == before publishing the != bit.
      INTEGER_OPERATORS = %i[+ - * % & | ^ < <= > >= == !=].freeze
      OVERFLOW = { :+ => 'sadd', :- => 'ssub', :* => 'smul' }.freeze
      BITWISE = { :& => 'and', :| => 'or', :^ => 'xor' }.freeze
      COMPARE = { :< => 'slt', :<= => 'sle', :> => 'sgt', :>= => 'sge', :== => 'eq', :!= => 'ne' }.freeze

      def ordinary_send(transform, receiver, args, block, setter)
        argc = args.size
        arguments =
          "ptr %env, i64 %self, i64 #{receiver}, ptr #{transform.string(@message.to_s)}, ptr #{transform.literal_cache([:method_name, @message])}, i64 #{argc}, ptr #{transform.argument_array(args)}, i32 #{@receiver_is_self ? 0 : 1}, i32 #{@has_keyword_hash ? 1 : 0}, ptr #{transform.string(@file || transform.source_path)}, i64 #{@line || 1}, i64 #{block}, i32 #{setter ? 1 : 0}, i32 #{@catches_break ? 1 : 0}"
        transform.push_checked_call('nat_llvm_send_checked_cached', arguments)
      end

      def integer_operation(transform, left, right, slow)
        if (predicate = COMPARE[@message])
          # Signed comparison preserves order on tagged integers.
          test = transform.value("icmp #{predicate} i64 #{left}, #{right}")
          return transform.value("select i1 #{test}, i64 20, i64 0")
        end
        if (bitwise = BITWISE[@message])
          bits = transform.value("#{bitwise} i64 #{left}, #{right}")
          return @message == :^ ? transform.value("or i64 #{bits}, 1") : bits
        end
        return integer_remainder(transform, left, right, slow) if @message == :%

        # With x encoded as 2*x+1, remove the tag from the right operand.
        # Multiplication also halves the left operand, producing 2*x*y.
        right = transform.value("sub i64 #{right}, 1")
        left = transform.value("ashr i64 #{left}, 1") if @message == :*
        pair =
          transform.value(
            "call { i64, i1 } @llvm.#{OVERFLOW.fetch(@message)}.with.overflow.i64(i64 #{left}, i64 #{right})",
          )
        overflow = transform.value("extractvalue { i64, i1 } #{pair}, 1")
        ok = transform.name('fits')
        transform.emit "br i1 #{overflow}, label %#{slow}, label %#{ok}"
        transform.emit "#{ok}:"
        result = transform.value("extractvalue { i64, i1 } #{pair}, 0")
        @message == :* ? transform.value("or i64 #{result}, 1") : result
      end

      def integer_remainder(transform, left, right, slow)
        # Both operands are doubled, so srem cannot see INT_MIN / -1.
        x = transform.value("sub i64 #{left}, 1")
        y = transform.value("sub i64 #{right}, 1")
        zero = transform.value("icmp eq i64 #{y}, 0")
        ok = transform.name('nonzero')
        transform.emit "br i1 #{zero}, label %#{slow}, label %#{ok}"
        transform.emit "#{ok}:"
        rem = transform.value("srem i64 #{x}, #{y}")
        # Ruby's nonzero remainder takes the divisor's sign.
        signs = transform.value("xor i64 #{x}, #{y}")
        opposite = transform.value("icmp slt i64 #{signs}, 0")
        nonzero = transform.value("icmp ne i64 #{rem}, 0")
        adjust = transform.value("and i1 #{opposite}, #{nonzero}")
        corrected = transform.value("add i64 #{rem}, #{y}")
        result = transform.value("select i1 #{adjust}, i64 #{corrected}, i64 #{rem}")
        transform.value("or i64 #{result}, 1")
      end

      def method
        if @receiver_is_self
          :send
        else
          :public_send
        end
      end
    end
  end
end
