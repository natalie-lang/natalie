require_relative './base_pass'
require_relative './env_builder'

module Natalie
  class Compiler
    # This compiler pass marks VariableGet and VariabletSet instructions as
    # captured if they are used in a block (closure).
    # You can debug this pass with the `-d p2` CLI flag.
    class Pass2 < BasePass
      def initialize(instructions, compiler_context:)
        super()
        @compiler_context = compiler_context
        env = { vars: compiler_context[:vars], outer: nil, type: :top }
        # A Proc can expose its defining scope even if its body never reads a local.
        @proc_binding =
          instructions.any? { |i| i.is_a?(SendInstruction) && i.message == :binding && !i.receiver_is_self }
        @top_env = env
        @instructions = InstructionManager.new(instructions, env:)
        EnvBuilder.new(@instructions, env:).process
      end

      def transform
        @instructions.walk do |instruction|
          method = "transform_#{instruction.class.label}"
          send(method, instruction) if respond_to?(method, true)
        end
      end

      private

      # Prism permits yield in eval source because the binding may belong to
      # a method. Validate before running any code, including nested blocks.
      def transform_yield(instruction)
        scope = instruction.env
        invalid = false
        loop do
          case scope[:type]
          when :define_method
            return
          when :define_class, :define_module
            invalid = true
          when :top, :binding_eval
            return if scope[:type] == :top && !repl?
            scope[:eval_yield] = :invalid if invalid
            scope[:eval_yield] ||= :needs_method
            return
          end
          scope = scope.fetch(:outer)
        end
      end

      def transform_const_find(instruction)
        @top_env[:expose_locals] = true if instruction.name == :TOPLEVEL_BINDING
      end

      def transform_send(instruction)
        case instruction.message
        when :class_eval, :module_eval, :instance_eval
          return if instruction.with_block?
        when :binding, :eval, :local_variables, :send, :__send__
          # These calls can expose the entire lexical scope.
        else
          return
        end
        expose_locals(instruction.env)
      end

      def transform_define_block(instruction)
        expose_locals(instruction.env.fetch(:outer)) if @proc_binding
      end

      def expose_locals(env)
        loop do
          env = env.fetch(:outer) while env[:hoist]
          env[:expose_locals] = true
          break unless env[:type] == :define_block
          env = env.fetch(:outer)
        end
      end

      def transform_flip_flop(instruction)
        # Flip-flop state belongs to the enclosing method/top-level activation,
        # so closures share it, while separate activations remain independent.
        owner = instruction.env
        owner = owner.fetch(:outer) while owner[:hoist] || owner[:type] == :define_block
        @flip_flop_index = (@flip_flop_index || 0) + 1
        # A colon cannot occur in a Ruby local name, so this cannot alias a
        # user variable. The slot is always captured and needs no C++ identifier.
        instruction.state_name = "__flip_flop:#{@flip_flop_index}".to_sym
        instruction.meta = find_or_create_var(owner, instruction.state_name)
        instruction.meta[:captured] = true
        instruction.meta[:declared] = true
      end

      def transform_variable_declare(instruction)
        # A Binding can supply locals that Prism couldn't see when parsing
        # the literal. Let nested assignments check the binding at runtime.
        scope = instruction.env
        scope = scope.fetch(:outer) while scope[:hoist] || scope[:type] == :define_block
        local_only = instruction.local_only && scope[:type] != :binding_eval
        instruction.meta = find_or_create_var(instruction.env, instruction.name, local_only:)
      end

      def transform_variable_get(instruction)
        instruction.meta = find_or_create_var(instruction.env, instruction.name)
      end

      def transform_variable_set(instruction)
        # We need to mark the variable as captured in the odd case of:
        #
        #     foo = foo
        #
        previous_instruction = @instructions.peek_back(2)
        setting_to_itself =
          previous_instruction.is_a?(VariableGetInstruction) && previous_instruction.name == instruction.name

        instruction.meta =
          find_or_create_var(
            instruction.env,
            instruction.name,
            local_only: instruction.local_only,
            setting_to_itself: setting_to_itself,
          )
      end

      def find_or_create_var(env, name, local_only: false, setting_to_itself: false)
        raise "bad var name: #{name.inspect}" unless name =~ /^(?:[[:alpha:]]|_)[[:alnum:]]*/

        owning_env = env

        # "hoisted" envs don't ever own a variable
        while owning_env[:hoist]
          hoisted_out_of_env = owning_env
          owning_env = owning_env.fetch(:outer)
        end

        env = owning_env

        # Two easy cases where the variable gets marked as "captured":
        #
        # 1. We're in the REPL
        # 2. We're setting the variable to itself
        capturing = repl? || setting_to_itself

        # And one complicated case where it gets marked:
        #
        # 3. The variable is referenced from a block
        loop do
          if env.fetch(:vars).key?(name)
            var = env.dig(:vars, name)
            var[:captured] = true if capturing
            return var
          end

          if env.fetch(:type) == :define_block && !local_only && (outer = env.fetch(:outer))
            env = outer
            capturing = true
            env = env.fetch(:outer) while env[:hoist]
          else
            break
          end
        end

        var = { name: "#{name}_var", captured: false, declared: false, index: owning_env[:vars].size }

        # A nested block assignment can refer to a captured name that the
        # parser couldn't see. Keep its ordinary slot as a fallback.
        if env[:type] == :binding_eval && !local_only && !name.to_s.include?(':')
          var[:binding_local] = true
          var[:captured] = true
        end
        owning_env[:vars][name] = var

        # IfInstruction and TryInstruction code generation (for the C++
        # backend) needs to declare variables just prior to the C++ scope
        # where the variables are created so that the resulting semantics
        # match Ruby. Thus, in addition to hoisting each variable up, we
        # need to keep track of where it emerged so that it can be properly
        # initialized to nil.
        if hoisted_out_of_env
          hoisted_out_of_env[:hoisted_vars] ||= {}
          hoisted_out_of_env[:hoisted_vars][name] ||= var
        end

        var
      end

      def repl?
        @compiler_context[:repl]
      end

      class << self
        def debug_instructions(instructions)
          env = nil
          instructions.each_with_index do |instruction, index|
            desc = "#{index} #{instruction}"
            puts desc if instruction.is_a?(EndInstruction)
            unless env.equal?(instruction.env)
              env = instruction.env
              e = env
              vars = e[:vars].keys.sort.map { |v| "#{v} (mine)" }
              while (e[:hoist] || e.fetch(:type) == :define_block) && (e = e.fetch(:outer))
                vars += e[:vars].keys.sort
              end
              puts
              puts '== SCOPE ' \
                     "vars=[#{vars.join(', ')}] " \
                     "#{env.fetch(:type) == :define_block ? 'is_block ' : ''}" \
                     '=='
            end
            puts desc unless instruction.is_a?(EndInstruction)
          end
        end
      end
    end
  end
end
