require_relative 'debug_info'

module Natalie
  class Compiler
    class LlvmBackend
      # Shared LLVM emission state for instruction generate_llvm methods.
      # Each allocation happens in the entry block, including argument arrays and
      # conservative GC roots, so loops use a bounded amount of native stack.
      class IR
        # ParamKind in method.hpp; the bridge asserts this C-layout metadata ABI.
        PARAMETER_KINDS = %i[req opt rest keyreq key keyrest nokey block noblock].freeze

        # LLVM can use printable ASCII directly except for quotes and backslashes.
        STRING_BYTES_TO_ESCAPE = /["\\]|[^\x20-\x7e]/n

        SHARED_LOCAL_REGIONS = [TryInstruction, OnceInstruction, IsDefinedInstruction, FlipFlopInstruction].freeze

        DECLARATIONS = <<~LLVM.freeze
          @nat_llvm_integer_operators = external global i32
          declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)
          declare { i64, i1 } @llvm.ssub.with.overflow.i64(i64, i64)
          declare { i64, i1 } @llvm.smul.with.overflow.i64(i64, i64)
          declare i64 @nat_llvm_integer(ptr)
          declare i64 @nat_llvm_float(double)
          declare i32 @nat_llvm_autoload_checked(ptr, i64, ptr, ptr, ptr, ptr)
          declare i64 @nat_llvm_rational(ptr, i64, i64)
          declare i64 @nat_llvm_complex(i64)
          declare i32 @nat_llvm_string_checked(ptr, ptr, i64, ptr, i32, ptr, ptr)
          declare i64 @nat_llvm_symbol(ptr, i64)
          declare i64 @nat_llvm_array(i64, ptr)
          declare i64 @nat_llvm_array_shift(i64)
          declare i64 @nat_llvm_array_pop(i64)
          declare i64 @nat_llvm_object_class()
          declare i32 @nat_llvm_const_symbol_checked(ptr, i64, i64, i32, i32, ptr)
          declare i32 @nat_llvm_send_checked_cached(ptr, i64, i64, ptr, ptr, i64, ptr, i32, i32, ptr, i64, i64, i32, i32, ptr)
          declare i1 @nat_llvm_is_binding(i64)
          declare i32 @nat_llvm_binding_eval(ptr, i64, ptr, ptr, ptr)
          declare i32 @nat_llvm_eval_read(ptr, i64, ptr, i64, i64, ptr)
          declare i32 @nat_llvm_eval_write(ptr, ptr, i64, i64, i64, ptr)
          declare void @nat_llvm_local_names(ptr, ptr, i64)
          declare void @nat_llvm_build_vars(ptr, i64)
          declare void @nat_llvm_grow_vars(ptr, i64)
          declare i64 @nat_llvm_var_get(ptr, i64, i64)
          declare void @nat_llvm_var_set(ptr, i64, i64, i64)
          declare i64 @nat_llvm_block_checked_range(ptr, i64, ptr, i32, ptr, ptr)
          declare i32 @nat_llvm_install_method_checked_range(ptr, i64, ptr, ptr, i32, ptr, ptr, ptr)
          declare i64 @nat_llvm_arg(ptr, i64)
          declare i32 @nat_llvm_check_args_checked(ptr, ptr, i64, i64, i32, i64, ptr, ptr)
          declare i64 @nat_llvm_args_array(ptr, i32)
          declare i32 @nat_llvm_block_args_checked(ptr, ptr, i64, i64, i32, i32, ptr)
          declare i32 @nat_llvm_check_eval_yield(ptr, i32, ptr)
          declare i32 @nat_llvm_yield_checked(ptr, i64, ptr, i32, ptr)
          declare i32 @nat_llvm_global_get_checked(ptr, ptr, ptr)
          declare i32 @nat_llvm_global_set_checked(ptr, ptr, i64, ptr)
          declare i32 @nat_llvm_hash_checked(ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_range_checked(ptr, i64, i64, i32, ptr)
          declare i32 @nat_llvm_ivar_get_cached_symbol_checked(ptr, i64, i64, ptr, ptr)
          declare i32 @nat_llvm_ivar_set_symbol_checked(ptr, i64, i64, i64, ptr)
          declare i32 @nat_llvm_const_set_checked(ptr, i64, ptr, i64, i32, ptr)
          declare i32 @nat_llvm_declare_type_checked(ptr, i64, i64, ptr, i64, ptr, i32, i32, i32, ptr)
          declare i32 @nat_llvm_load_checked(ptr, ptr, ptr, i32, ptr)
          declare i32 @nat_c_extension_load(ptr, ptr, ptr, i64, ptr)
          declare i64 @nat_llvm_args_empty(ptr, ptr, i32)
          declare i64 @nat_llvm_args_shift(ptr, ptr, i32)
          declare i64 @nat_llvm_args_pop(ptr, ptr, i32)
          declare i64 @nat_llvm_lambda(ptr, i64)
          declare i64 @nat_llvm_push_block(ptr, ptr, i32)
          declare i32 @nat_llvm_send_dynamic_checked(ptr, i64, i64, ptr, i64, ptr, i32, i32, ptr, i64, i64, i32, i32, ptr)
          declare i32 @nat_llvm_array_concat_checked(ptr, i64, i64, ptr)
          declare void @nat_llvm_array_push(i64, i64)
          declare i32 @nat_llvm_to_array_checked(ptr, i64, ptr)
          declare i32 @nat_llvm_yield_array_checked(ptr, i64, i32, ptr)
          declare i32 @nat_llvm_regexp_checked(ptr, ptr, i64, i32, i32, ptr, ptr)
          declare i32 @nat_llvm_once_checked(ptr, i64, ptr, ptr, ptr, ptr, ptr, ptr)
          declare i32 @nat_llvm_string_regexp_checked(ptr, i64, i32, i32, ptr)
          declare i32 @nat_llvm_string_append_checked(ptr, i64, i64, ptr)
          declare i32 @nat_llvm_case_equal_checked(ptr, i64, i64, i32, ptr)
          declare i32 @nat_llvm_rescue_checked(ptr, i64, ptr, ptr, ptr, ptr, ptr, i64, ptr)
          declare i32 @nat_llvm_ensure_checked(ptr, i64, ptr, ptr, ptr, ptr, ptr, ptr)
          declare i32 @nat_llvm_jump_checked(ptr, i64, i32, i64, ptr)
          declare i32 @nat_llvm_return_checked(ptr, i64, ptr)
          declare i32 @nat_llvm_block_break_checked(ptr, i64, ptr)
          declare i32 @nat_llvm_match_exception_checked(ptr, ptr, i64, ptr)
          declare i64 @nat_llvm_rescued()
          declare i32 @nat_llvm_singleton_class_checked(ptr, i64, ptr)
          declare i32 @nat_llvm_with_singleton_checked(ptr, i64, ptr, ptr)
          declare void @nat_llvm_module_eval_string_scope(ptr, i64)
          declare i32 @nat_llvm_alias_checked(ptr, i64, i64, i64, ptr)
          declare i32 @nat_llvm_super_checked(ptr, i64, i64, ptr, i64, ptr, i32, i32, i32, ptr)
          declare i32 @nat_llvm_check_keywords_checked(ptr, ptr, i64, ptr, i64, ptr, i32, ptr)
          declare i32 @nat_llvm_keyword_get_checked(ptr, ptr, ptr, ptr)
          declare i32 @nat_llvm_keyword_present_checked(ptr, ptr, ptr, ptr)
          declare i32 @nat_llvm_keyword_rest_checked(ptr, ptr, i64, ptr, ptr)
          declare i64 @nat_llvm_pop_keywords(ptr)
          declare i32 @nat_llvm_hash_merge_checked(ptr, i64, i64, ptr)
          declare i32 @nat_llvm_loop_checkpoint(ptr, ptr)
          declare i32 @nat_llvm_loop_step_checked(ptr, i64, ptr, ptr, ptr, ptr, ptr, ptr, i64, i64, i64, ptr)
          declare i1 @nat_rust_is_block_redo(i32, i64, i64)
          declare i32 @nat_llvm_run_entry(ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_run_library_initializer(ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_repl_eval(ptr, ptr, ptr)
          declare i32 @nat_llvm_cvar_get_checked(ptr, ptr, i32, ptr)
          declare i32 @nat_llvm_rust_call_checked(ptr, i64, ptr, ptr, i64, ptr)
          declare i32 @nat_llvm_rust_call_forward_checked(ptr, i64, ptr, ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_cvar_set_checked(ptr, ptr, i64, ptr)
          declare i32 @nat_llvm_alias_global_checked(ptr, i64, i64, ptr)
          declare i32 @nat_llvm_undef_method_checked(ptr, i64, i64, ptr)
          declare i32 @nat_llvm_is_defined_checked(ptr, i64, ptr, ptr, ptr, ptr, ptr, ptr)
          declare i32 @nat_llvm_method_defined_checked(ptr, i64, ptr, i32, ptr)
          declare i32 @nat_llvm_ivar_defined_symbol_checked(ptr, i64, i64, ptr)
          declare i32 @nat_llvm_global_defined_checked(ptr, ptr, ptr)
          declare i64 @nat_llvm_last_match(ptr)
          declare i64 @nat_llvm_array_empty(i64)
          declare i32 @nat_llvm_hash_put_checked(ptr, i64, i64, i64, ptr)
          declare i32 @nat_llvm_hash_delete_checked(ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_hash_has_key_checked(ptr, i64, ptr, ptr)
          declare i32 @nat_llvm_dup_object_checked(ptr, i64, ptr)
          declare i32 @nat_llvm_check_defined_checked(ptr, i64, ptr)
          declare void @nat_llvm_set_zero(ptr, ptr)
          declare void @nat_llvm_set_location(ptr, ptr, i64)
          declare i32 @nat_llvm_warn_checked(ptr, i64, ptr, i32, ptr)
        LLVM

        def initialize(
          instructions,
          source_path:,
          shared: nil,
          function_name: 'nat_llvm_eval',
          scope: nil,
          required_files: {},
          module_initializer: false,
          initializer_name: nil,
          entrypoint: 'nat_llvm_eval',
          repl: false,
          units: nil,
          module_entry: false,
          region_stack: nil,
          next_point: nil,
          block_redo_point: nil,
          loop_points: nil,
          debug_info: false,
          debug_name: nil,
          source_location: nil
        )
          @instructions = instructions
          @source_path = source_path
          @stack = []
          @shared =
            shared ||
              {
                globals: [],
                functions: [],
                strings: {
                },
                serial: 0,
                module_initializer: module_initializer,
                initializer_name: initializer_name,
                entrypoint: entrypoint,
                repl: repl,
                units: units,
                external_files: {
                },
                unit_main: function_name == 'nat_llvm_eval',
                debug: debug_info ? DebugInfo.new(source_path) : nil,
              }
          @globals = @shared[:globals]
          @function_name = function_name
          @scope = scope
          @required_files = required_files
          @module_entry = module_entry
          @allocas = []
          @body = []
          @scope_env = @scope || top_scope
          @region_stack = region_stack
          unless @region_stack || @shared[:repl] || @scope_env[:expose_locals] ||
                   shared_local_regions?(@instructions.to_a)
            @local_variables = {}
          end
          @next_point = next_point
          @block_redo_point = block_redo_point
          @loop_points = loop_points
          @debug = @shared[:debug]
          @debug_name = debug_name || '<main>'
          @function_location =
            source_location || @instructions.to_a.find { |i| i.source_location }&.source_location || [@source_path, 1]
          @location = @function_location
          @parameters = %w[env self]
          @parameters += %w[args block] unless @function_name == 'nat_llvm_eval'
          @parameters += %w[frame exception] if @region_stack
          @parameters << 'outcome'
          @subprogram = @debug&.function(@debug_name, *@function_location, @parameters)
        end

        def generate
          if @region_stack
            @stack =
              @region_stack.each_with_index.map do |operand, index|
                next operand if operand.is_a?(Integer)
                ptr = value("getelementptr i64, ptr %frame, i64 #{index}")
                value("load volatile i64, ptr #{ptr}")
              end
          end
          if @function_name == 'nat_llvm_eval' && !@shared[:module_initializer] && !@shared[:repl]
            emit "call void @nat_llvm_set_zero(ptr %env, ptr #{string(@source_path)})"
          end

          if @scope_env[:eval_yield] && !@region_stack
            checked_call('nat_llvm_check_eval_yield', "ptr %env, i32 #{@scope_env[:eval_yield] == :invalid ? 1 : 0}")
          end
          transform(@instructions)
          anonymous = @shared.fetch(:anonymous_vars, {}).fetch(@scope_env.object_id, {})
          unless @region_stack
            build_vars = @function_name == 'nat_llvm_eval' && @shared[:repl] ? 'grow_vars' : 'build_vars'
            vars = @scope_env.fetch(:vars)
            count = vars.size + anonymous.size
            # Native stack slots are sufficient when the frame has no shared locals.
            count = 0 if @local_variables && anonymous.empty? && vars.none? { |_, var| var.fetch(:captured) }
            if count > 0 && (@scope_env[:expose_locals] || @shared[:repl])
              names =
                vars
                  .map do |name, var|
                    next '' if var[:binding_local] || var[:eval_depth] || name.to_s.include?(':')
                    @scope_env[:implicit_parameters]&.include?(name) ? ":#{name}" : name.to_s
                  end
                  .join("\n")
              @body.unshift(
                code_line(
                  "call void @nat_llvm_local_names(ptr %env, ptr #{string(names)}, i64 #{names.bytesize})",
                  @function_location,
                ),
              )
            end
            @body.unshift(code_line("call void @nat_llvm_#{build_vars}(ptr %env, i64 #{count})", @function_location))
          end
          if @function_name == 'nat_llvm_eval' || @module_entry
            symbols =
              @shared
                .fetch(:source_symbols, {})
                .flat_map do |text, pointer|
                  call = "call i64 @nat_llvm_symbol(ptr #{pointer}, i64 #{text.bytesize})"
                  slot = @shared[:symbol_slots]&.[](text)
                  next code_line(call, @function_location) unless slot

                  id = "%#{name('symbol')}"
                  [
                    code_line("#{id} = #{call}", @function_location),
                    code_line("store atomic i64 #{id}, ptr #{slot} release, align 8", @function_location),
                  ]
                end
            @body.unshift(*symbols)
          end
          result = @stack.last || 4
          emit_return(result)
          # Generated parsers can spend minutes in InstCombine on a single huge function.
          attributes = @body.size >= 50_000 ? ' noinline optnone' : ''
          function = <<~LLVM
            define #{@module_entry ? 'hidden' : 'internal'} i32 @#{llvm_function_name}(ptr %env, i64 %self#{@function_name == 'nat_llvm_eval' ? '' : ', ptr %args, ptr %block'}#{@region_stack ? ', ptr %frame, ptr %exception' : ''}, ptr %outcome) uwtable#{attributes}#{@subprogram ? " !dbg #{@subprogram}" : ''} {
            entry:
            #{@allocas.join("\n")}
            #{@debug&.parameters(@subprogram, *@function_location, @parameters)}
            #{@body.join("\n")}
            }
          LLVM
          return function unless @function_name == 'nat_llvm_eval' || @module_entry
          if !@module_entry && (units = @shared[:units])
            units.linked_paths.each { |path, name| @globals << "#{name} = hidden #{string_constant(path)}" }
          end
          output = <<~LLVM
            ; Natalie experimental LLVM backend (64-bit hosts)
            ; Source: #{@source_path.inspect}
            #{@globals.join("\n")}
            #{DECLARATIONS}
            #{@debug ? 'declare void @llvm.dbg.value(metadata, metadata, metadata)' : ''}
            #{@shared[:external_files].values.join("\n")}
            #{@shared[:functions].join("\n")}
            #{function}
          LLVM
          return output + (@debug&.generate || '') if @module_entry
          output + <<~LLVM + program_entrypoints + (@debug&.generate || '')
            define #{@shared[:module_initializer] || @shared[:repl] ? 'hidden ' : ''}i32 @#{@shared[:entrypoint]}(ptr %env, i64 %self, ptr %outcome) uwtable {
            entry:
              %status = call i32 @nat_llvm_run_entry(ptr %env, i64 %self, ptr @nat_llvm_eval_body, ptr %outcome)
              ret i32 %status
            }
          LLVM
        end

        # The exported entry points of a shared library, object, or REPL
        # input: `nat_init_<name>` and the REPL's `EVAL`. Both report a Ruby
        # exception as a status.
        def program_entrypoints
          entry = @shared[:entrypoint]
          definitions = []
          if (name = @shared[:initializer_name])
            definitions << <<~LLVM
              define i32 @nat_init_#{name}(ptr %env, i64 %self, ptr %outcome) uwtable {
              entry:
                %status = call i32 @nat_llvm_run_library_initializer(ptr %env, i64 %self, ptr @#{entry}, ptr %outcome)
                ret i32 %status
              }
            LLVM
          end
          definitions << <<~LLVM if @shared[:repl]
              define i32 @nat_eval_binding(ptr %env, i64 %self, ptr %result) uwtable {
              entry:
                %status = call i32 @nat_llvm_eval_body(ptr %env, i64 %self, ptr %result)
                ret i32 %status
              }

              define i32 @EVAL(ptr %env, ptr %result) uwtable {
              entry:
                %status = call i32 @nat_llvm_repl_eval(ptr %env, ptr %result, ptr @#{entry})
                ret i32 %status
              }
            LLVM
          definitions.join
        end

        def function_block
          @function_name == 'nat_llvm_eval' ? 'null' : '%block'
        end

        def top_scope
          env = @instructions.to_a.first&.env
          return { vars: {} } unless env
          env = env[:outer] while env[:outer]
          env
        end

        def llvm_function_name
          @function_name == 'nat_llvm_eval' ? 'nat_llvm_eval_body' : @function_name
        end

        def function(body, scope:, next_point: nil, block_redo_point: nil, debug_name: nil, source_location: @location)
          fn = name('fn')
          @shared[:functions] << self
            .class
            .new(
              body,
              source_path: @source_path,
              shared: @shared,
              function_name: fn,
              scope: scope,
              next_point: next_point,
              block_redo_point: block_redo_point,
              required_files: @required_files,
              debug_name: debug_name || "#{@debug_name} (scope)",
              source_location: source_location,
            )
            .generate
          "@#{fn}"
        end

        def function_args
          @function_name == 'nat_llvm_eval' ? 'null' : '%args'
        end

        # A data symbol defined by a native object linked into the program.
        def external_global(name, type)
          @shared[:external_globals] ||= {}
          @shared[:external_globals][name] ||= begin
            @globals << "@#{name} = external global #{type}"
            "@#{name}"
          end
        end

        def rust_function(name)
          @shared[:rust_functions] ||= {}
          @shared[:rust_functions][name] ||= begin
            function = "@#{name}"
            @globals << "declare i32 #{function}(ptr, i64, ptr, i64, ptr, ptr)"
            function
          end
        end

        def jump_token(key)
          @shared[:jump_tokens] ||= {}
          @shared[:jump_tokens][[@source_path, key]] ||= begin
            # Addresses are unique across independently compiled objects and
            # shared libraries, unlike per-compilation integer counters.
            token = "@#{name('jump_token')}"
            @globals << "#{token} = private global i8 0, align 1"
            "ptrtoint (ptr #{token} to i64)"
          end
        end

        def region(body, baseline)
          fn = name('region')
          child =
            self.class.new(
              body,
              source_path: @source_path,
              shared: @shared,
              function_name: fn,
              scope: @scope_env,
              required_files: @required_files,
              region_stack: baseline,
              loop_points: @loop_points,
              next_point: @next_point,
              block_redo_point: @block_redo_point,
              debug_name: "#{@debug_name} (callback)",
              source_location: @location,
            )
          @shared[:functions] << child.generate
          ["@#{fn}", [child.stack.size - 1, 0].max]
        end

        def shared_local_regions?(instructions)
          instructions.any? { |instruction| SHARED_LOCAL_REGIONS.any? { |type| instruction.is_a?(type) } }
        end

        def with_loop(points)
          previous = @loop_points
          @loop_points = points
          yield
        ensure
          @loop_points = previous
        end

        def loop_jump(kind, value = '4')
          raise CompileError, "LLVM: #{kind} outside a loop" unless @loop_points
          target = @loop_points.fetch(kind)
          return jump(value, target, return_jump: true) unless @loop_points[:result]

          emit "store volatile i64 #{value}, ptr #{@loop_points[:result]}" if kind == :break
          checked_call('nat_llvm_loop_checkpoint', 'ptr %env') if kind == :redo
          emit "br label %#{target}"
          emit "#{name('unreachable')}:"
          push('4')
        end

        def start_block_body
          return unless @block_redo_point
          @block_redo_label = name('block_body')
          emit "br label %#{@block_redo_label}"
          emit "#{@block_redo_label}:"
        end

        def block_redo
          raise CompileError, 'LLVM: redo outside a block' unless @block_redo_point
          if @block_redo_label
            emit "br label %#{@block_redo_label}"
            emit "#{name('unreachable')}:"
            push('4')
          else
            jump('4', @block_redo_point, return_jump: true)
          end
        end

        def jump(value, point, return_jump:)
          arguments = "ptr %env, i64 #{value}, i32 #{return_jump ? 1 : 0}, i64 #{point}"
          exit_with('nat_llvm_jump_checked', arguments)
        end

        def exit_with(function, arguments)
          status = value("call i32 @#{function}(#{arguments}, ptr %outcome)")
          emit "ret i32 #{status}"
          emit "#{name('unreachable')}:"
          push('4')
        end

        def function_exception
          @region_stack ? '%exception' : 'null'
        end

        def ruby_return(value)
          if @region_stack || @scope_env[:type] == :define_block
            exit_with('nat_llvm_return_checked', "ptr %env, i64 #{value}")
          else
            return_value(value)
          end
        end

        def return_value(value)
          if @region_stack
            jump(value, @next_point, return_jump: true)
            return
          end
          emit_return(value)
          emit "#{name('unreachable')}:"
          push('4')
        end

        def emit_return(value)
          emit "store volatile i64 #{value}, ptr %outcome"
          emit 'ret i32 0'
        end

        def loaded_file(path)
          if (units = @shared[:units])
            units.load(path)
            fn = units.entrypoint(path)
            unless path == @source_path && !@shared[:unit_main]
              @shared[:external_files][[:file, path]] = "declare hidden i32 @#{fn}(ptr, i64, ptr, ptr, ptr)"
            end
            return "@#{fn}"
          end
          @shared[:loaded_files] ||= {}
          return @shared[:loaded_files][path] if @shared[:loaded_files].key?(path)
          file = @required_files.fetch(path)
          fn = name('loaded')
          @shared[:loaded_files][path] = "@#{fn}"
          @shared[:functions] << self
            .class
            .new(
              file.instructions,
              source_path: path,
              shared: @shared,
              function_name: fn,
              required_files: @required_files,
              debug_name: "<required #{File.basename(path)}>",
            )
            .generate
          "@#{fn}"
        end

        def init_c_extension(initializer, dependencies)
          @shared[:external_files][[:c_extension, initializer]] = "declare hidden void @#{initializer}()"
          table = 'null'
          unless dependencies.empty?
            # Match NatCRequire in natalie_c_extension.h.
            type = '{ ptr, ptr, ptr }'
            rows =
              dependencies.map do |feature, path|
                body = loaded_file(path)
                "#{type} { ptr #{string(feature)}, ptr #{file_path(path)}, ptr #{body} }"
              end
            table = "@#{name('c_requirements')}"
            @globals << "#{table} = private constant [#{rows.size} x #{type}] [#{rows.join(', ')}]"
          end
          push_checked_call(
            'nat_c_extension_load',
            "ptr %env, ptr @#{initializer}, ptr #{table}, i64 #{dependencies.size}",
          )
        end

        def binding_eval_scope?(env)
          env = env.fetch(:outer) while env[:hoist] || env[:type] == :define_block
          env[:type] == :binding_eval
        end

        # Pass2 already resolves each local to its owning scope. Count Ruby
        # scopes here; the bridge skips its callback environment at each hop.
        def variable_address(instruction)
          env = instruction.env
          env = env[:outer] while env[:hoist]
          depth = 0
          until env[:vars].values.any? { |var| var.equal?(instruction.meta) }
            env = env.fetch(:outer)
            env = env[:outer] while env[:hoist]
            depth += 1
          end
          [depth + instruction.meta.fetch(:eval_depth, 0), instruction.meta.fetch(:index)]
        end

        def local_variable_slot(instruction)
          return unless @local_variables && !instruction.meta.fetch(:captured)
          depth, index = variable_address(instruction)
          return unless depth.zero?

          # LLVM can promote the working copy to SSA. The separate volatile
          # slot keeps the current Ruby value visible to stack scanning even
          # across arbitrary calls and collections on other threads.
          @local_variables[index] ||= begin
            local = "%#{name('local')}"
            @allocas << "  #{local} = alloca i64, align 8"
            @allocas << "  store i64 4, ptr #{local}"
            [local, slot('local_root')]
          end
        end

        def anonymous_variable(instruction, name, create: false)
          @shared[:anonymous_vars] ||= {}
          env = instruction.env
          env = env[:outer] while env[:hoist]
          depth = 0
          loop do
            vars = @shared[:anonymous_vars][env.object_id] ||= {}
            vars[name] ||= env.fetch(:vars).size + vars.size if create
            return depth, vars.fetch(name) if vars.key?(name)
            break unless env[:type] == :define_block
            env = env.fetch(:outer)
            env = env[:outer] while env[:hoist]
            depth += 1
          end
          raise CompileError, "LLVM: unbound anonymous #{name}"
        end

        attr_reader :stack, :source_path

        def transform(instructions)
          previous = @current_instructions
          @current_instructions =
            instructions.is_a?(InstructionManager) ? instructions : InstructionManager.new(instructions)
          @current_instructions.walk do |instruction|
            @location = instruction.source_location || @location
            instruction.generate_llvm(self)
          end
        ensure
          @current_instructions = previous
        end

        def fetch_block_of_instructions(**options)
          @current_instructions.fetch_block(**options)
        end

        def push(operand)
          @stack << operand
        end

        def peek
          @stack.last || raise(CompileError, 'LLVM: instruction stack underflow')
        end

        def argument_array(args)
          return 'null' if args.empty?
          array = "%#{name('args')}"
          @allocas << "  #{array} = alloca [#{args.size} x i64], align 8"
          args.each_with_index do |arg, index|
            ptr = value("getelementptr [#{args.size} x i64], ptr #{array}, i64 0, i64 #{index}")
            emit "store i64 #{arg}, ptr #{ptr}"
          end
          array
        end

        def literal_cache(key)
          @shared[:literal_caches] ||= {}
          @shared[:literal_caches][key] ||= begin
            cache = "@#{name('literal_cache')}"
            @globals << "#{cache} = private global ptr null, align 8"
            cache
          end
        end

        def ivar_read_cache
          cache = "@#{name('ivar_cache')}"
          @globals << "#{cache} = private global i64 0, align 8"
          cache
        end

        # Keep in sync with env::SourceRange. A block uses this unique
        # address as its next target, so the constant must retain its identity.
        def source_range(range)
          path, absolute, first_line, first_column, last_line, last_column = range
          id = "@#{name('source_range')}"
          fields =
            "ptr #{string(path)}, ptr #{absolute ? string(absolute) : 'null'}, i32 #{first_line}, i32 #{first_column}, i32 #{last_line}, i32 #{last_column}"
          @globals << "#{id} = private constant { ptr, ptr, i32, i32, i32, i32 } { #{fields} }, align 8"
          id
        end

        def parameter_table(parameters)
          return 'null' if parameters.empty?
          @shared[:parameter_tables] ||= {}
          @shared[:parameter_tables][parameters] ||= begin
            entries =
              parameters.map do |kind, name|
                id = PARAMETER_KINDS.index(kind) || raise(CompileError, "LLVM: unknown parameter kind #{kind}")
                "{ i8, ptr } { i8 #{id + 1}, ptr #{name ? string(name.to_s) : 'null'} }"
              end
            entries << '{ i8, ptr } { i8 0, ptr null }'
            table = "@#{name('parameters')}"
            @globals << "#{table} = private constant [#{entries.size} x { i8, ptr }] [#{entries.join(', ')}], align 8"
            table
          end
        end

        def keyword_names(names)
          argument_array(names.map { |key| symbol_value(key) })
        end

        def truthy(operand)
          non_nil = value("icmp ne i64 #{operand}, 4")
          non_false = value("icmp ne i64 #{operand}, 0")
          value("and i1 #{non_nil}, #{non_false}")
        end

        def push_call(call)
          result = value(call)
          # Volatile stack slots keep objects visible to the conservative collector,
          # including values LLVM would otherwise keep only in registers.
          root = slot('root')
          emit "store volatile i64 #{result}, ptr #{root}"
          @stack << result
        end

        def push_checked_call(function, arguments)
          payload = checked_call(function, arguments)
          push(value("load volatile i64, ptr #{payload}"))
        end

        def checked_call(function, arguments)
          payload = slot('outcome')
          status = value("call i32 @#{function}(#{arguments}, ptr #{payload})")
          check_outcome(status, payload)
          payload
        end

        def check_outcome(status, payload)
          ok = value("icmp eq i32 #{status}, 0")
          success = name('success')
          exit = name('ruby_exit')
          emit "br i1 #{ok}, label %#{success}, label %#{exit}"
          emit "#{exit}:"
          pending = value("load volatile i64, ptr #{payload}")
          if @block_redo_label
            redo_jump =
              value("call i1 @nat_rust_is_block_redo(i32 #{status}, i64 #{pending}, i64 #{@block_redo_point})")
            propagate = name('propagate_exit')
            emit "br i1 #{redo_jump}, label %#{@block_redo_label}, label %#{propagate}"
            emit "#{propagate}:"
          end
          emit "store volatile i64 #{pending}, ptr %outcome"
          emit "ret i32 #{status}"
          emit "#{success}:"
        end

        def slot(prefix)
          ptr = "%#{name(prefix)}"
          @allocas << "  #{ptr} = alloca i64, align 8"
          @allocas << "  store volatile i64 4, ptr #{ptr}"
          ptr
        end

        def symbol_name(name)
          @shared[:source_symbols] ||= {}
          @shared[:source_symbols][name] ||= string(name)
        end

        # The unit registers source symbols before executing its body. Keep
        # the permanent ID for each referenced name, shared by nested functions
        # but private to this unit. Repeated loads can initialize it concurrently.
        def symbol_value(symbol)
          text = symbol.to_s
          symbol_name(text)
          @shared[:symbol_slots] ||= {}
          slot =
            @shared[:symbol_slots][text] ||= begin
              global = "@#{name('symbol_slot')}"
              @globals << "#{global} = private global i64 0, align 8"
              global
            end
          value("load atomic i64, ptr #{slot} acquire, align 8")
        end

        def set_location(file, line)
          return unless file && line
          emit "call void @nat_llvm_set_location(ptr %env, ptr #{file_path(file)}, i64 #{line})"
        end

        # The archive cannot know the prefix of the eventual installation.
        # Resolve its C path strings when linking the consuming program.
        def file_path(path)
          paths = @shared[:units]&.archive_paths
          return string(path) unless paths && path.start_with?("#{Layout::ROOT}/")

          name = paths[path] ||= "@nat_rubygems_path_#{paths.size}"
          @shared[:external_files][[:path, path]] = "#{name} = external hidden constant i8"
          name
        end

        def string_constant(str)
          escaped = str.b.gsub(STRING_BYTES_TO_ESCAPE) { |byte| "\\#{byte.unpack1('H*')}" }
          "constant [#{str.bytesize + 1} x i8] c\"#{escaped}\\00\""
        end

        def string(str)
          @shared[:strings][str] ||= begin
            global = "@#{name('str')}"
            @globals << "#{global} = private unnamed_addr #{string_constant(str)}"
            global
          end
        end

        def value(expression)
          var = "%#{name('v')}"
          emit "#{var} = #{expression}"
          var
        end

        def name(prefix)
          @shared[:serial] += 1
          "#{prefix}#{@shared[:serial]}"
        end

        def pop(count = nil)
          if count
            raise CompileError, 'LLVM: instruction stack underflow' if @stack.size < count
            @stack.pop(count)
          else
            @stack.pop || raise(CompileError, 'LLVM: instruction stack underflow')
          end
        end

        def code_line(line, location = @location)
          if @debug && !line.end_with?(':')
            "  #{line}, !dbg #{@debug.location(@subprogram, *location)}"
          else
            "  #{line}"
          end
        end

        def emit(line)
          @body << code_line(line)
        end

        def unsupported(instruction, reason = nil)
          raise CompileError, "LLVM backend does not support #{instruction}#{": #{reason}" if reason}"
        end
      end
    end
  end
end
