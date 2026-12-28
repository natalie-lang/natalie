require 'digest'
require 'shellwords'
require_relative 'code_macro'
require_relative 'gem_resolver'
require_relative 'rubygems_cache'

module Natalie
  class Compiler
    class MacroExpander
      include ComptimeValues

      class MacroError < StandardError
      end
      class LoadPathMacroError < MacroError
      end

      def initialize(load_path:, compiler_options:, compiler_context:, log_load_error:)
        @load_path = load_path
        @compiler_options = compiler_options
        @program_cache = compiler_context[:program_cache]
        @compiler_context = compiler_context
        @log_load_error = log_load_error
        @required_ruby_files = @compiler_context[:required_ruby_files]
        @code_macros = {}
        @imported_code_macros = {}
        @expanding_code_macros = []
        if @compiler_context[:rubygems_cache_build]
          @compiler_context[:rubygems_feature_lookups] = []
          @compiler_context[:rubygems_resolution_log] = []
          @compiler_context[:rubygems_source_digests] = {}
          @compiler_context[:archive_paths] = {}
        end
      end

      attr_reader :node, :load_path, :depth

      def close
        @gem_resolver&.close
        @code_macros.each_value { |definitions| definitions.each_value(&:close) }
      end

      # Eval-like calls that can take a static string or a block
      EVALISH_STRING_TO_BLOCK = %i[class_eval instance_eval module_eval].freeze

      MACROS = %i[autoload autoload_relative eval gem include_str! load require require_relative].concat(
        EVALISH_STRING_TO_BLOCK,
      ).freeze

      def expand(call_node, locals:, depth:, file:)
        if call_node.receiver.nil?
          return define_code_macro(call_node, file) if call_node.name == :define_macro!

          if (macro = find_code_macro(file.path, call_node.name))
            return expand_code_macro(call_node, macro, file.path, locals)
          end
        end

        if (macro_name = get_macro_name(call_node))
          run_macro(macro_name, call_node, current_path: file.path, locals: locals, depth: depth)
        else
          call_node
        end
      end

      def import_code_macros(from:, into:, line:)
        definitions = @code_macros[from]
        return unless definitions

        imports = (@imported_code_macros[into] ||= {})
        definitions.each do |name, macro|
          existing = find_code_macro(into, name)
          if existing && !existing.equal?(macro)
            raise CompileError, "#{into}:#{line}: macro #{name} is defined by both #{existing.path} and #{from}"
          end
          imports[name] = macro
        end
      end

      # Literal eval strings share the caller's locals, but have no real
      # filename. A file required inside the eval has its own context.
      def within_eval(path)
        previous = @eval_path
        @eval_path = path
        yield
      ensure
        @eval_path = previous
      end

      def within_code_macro(macro)
        @expanding_code_macros << macro
        yield
      ensure
        @expanding_code_macros.pop
      end

      private

      def find_code_macro(path, name)
        @code_macros[path]&.[](name) || @imported_code_macros[path]&.[](name)
      end

      def define_code_macro(expr, file)
        location = "#{file.path}:#{expr.start_line}"
        statements = file.ast
        statements = statements.statements if statements.is_a?(Prism::ProgramNode)
        unless statements.is_a?(Prism::StatementsNode) && statements.body.include?(expr)
          raise CompileError, "#{location}: define_macro! must be a top-level statement"
        end

        arguments = expr.arguments&.arguments || []
        name = arguments.first
        unless arguments.size == 1 && name.is_a?(Prism::StringNode) && name.unescaped.match?(/\A[a-z_]\w*!\z/) &&
                 expr.block.is_a?(Prism::BlockNode)
          raise CompileError, "#{location}: define_macro! expects a bang name as a string literal and a block"
        end

        name = name.unescaped.to_sym
        if name == :define_macro! || MACROS.include?(name) || Pass1::NATIVE_MACROS.key?(name) ||
             find_code_macro(file.path, name)
          raise CompileError, "#{location}: macro #{name} is already defined"
        end

        definitions = (@code_macros[file.path] ||= {})
        definitions[name] = CodeMacro.new(expr.block, path: file.path)
        Prism.nil_node(location: expr.location)
      end

      def expand_code_macro(expr, macro, path, locals)
        raise CompileError, 'recursive macro expansion' if @expanding_code_macros.include?(macro)
        raise CompileError, 'macro calls do not take a block' if expr.block

        arguments =
          (expr.arguments&.arguments || []).map { |arg| comptime_string(arg, path:) if compile_time_string?(arg) }
        source, private_locals, inputs =
          macro.expand(
            arguments,
            call_path: path,
            options: @compiler_options,
            load_path:,
            program_cache: @program_cache,
          )
        if @program_cache
          if inputs.is_a?(Hash)
            inputs.each { |file, content| @program_cache.record(file, content) }
          else
            @program_cache.bypass!
          end
        end
        unless source.is_a?(String) && private_locals.is_a?(Array) &&
                 private_locals.all? { |local| local.is_a?(String) && local.match?(/\A[a-z_]\w*\z/) }
          raise CompileError, 'macro body must return an expansion from call.expand_ruby'
        end

        # Lambda parameters shadow caller locals even when the expansion uses the same name.
        defaults = private_locals.map { |local| "#{local} = nil" }
        parameters = defaults.empty? ? '' : "(#{defaults.join(', ')})"
        parser = Natalie::Parser.new("->#{parameters} do\n#{source}\nend.call", path, locals:, line: expr.start_line)
        [:code_macro, macro, parser.ast.statements]
      rescue CompileError, Parser::ParseError => error
        raise CompileError, "#{path}:#{expr.start_line}: #{expr.name}: #{error.message}"
      end

      def get_macro_name(node)
        if node.type == :call_node && node.receiver.nil?
          if EVALISH_STRING_TO_BLOCK.include?(node.name)
            :evalish_string_to_block
          elsif MACROS.include?(node.name)
            node.name
          end
        else
          get_hidden_macro_name(node)
        end
      end

      # "Hidden macros" are just regular-looking Ruby code we intercept at compile-time.
      # We will try to support common Ruby idioms here that cannot be done at runtime.
      def get_hidden_macro_name(node)
        return :autoload_relative if node.name == :autoload_relative

        if node.type == :call_node && node.receiver&.type == :global_variable_read_node &&
             %i[$LOAD_PATH $:].include?(node.receiver.name) && %i[<< unshift].include?(node.name)
          :update_load_path
        elsif node.name == :eval && node.block.nil? && !node.safe_navigation? && node.arguments&.arguments&.size == 1 &&
              compile_time_string?(node.arguments.arguments.first)
          :binding_eval
        elsif node.type == :call_node && EVALISH_STRING_TO_BLOCK.include?(node.name) && node.block.nil? &&
              node.arguments&.arguments&.size == 1 && compile_time_string?(node.arguments.arguments.first)
          :evalish_string_to_block
        end
      end

      def run_macro(macro_name, expr, current_path:, locals:, depth:)
        send("macro_#{macro_name}", expr: expr, current_path: current_path, locals: locals, depth: depth)
      end

      EXTENSIONS_TO_TRY = ['.rb', '.rs', '.natext', ''].freeze

      def macro_autoload(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        const_node, path_node = args
        const = comptime_symbol(const_node, path: current_path)
        path = static_load_path(path_node, current_path:)
        unless path
          return(
            drop_load_error(
              "cannot load such file #{path_node.inspect} at #{current_path}##{expr.location.start_line}",
              location: expr.location,
            )
          )
        end

        body = expand_required_feature(path, expr:, current_path:)
        unless body
          return(
            drop_load_error(
              "cannot load such file #{path} at #{current_path}##{expr.location.start_line}",
              location: expr.location,
            )
          )
        end

        [:autoload_const, const, path, body]
      end

      # Compile the feature like require_relative, but pass its body to the
      # normal Ruby method so registration stays lazy and honors the receiver.
      def macro_autoload_relative(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        return expr unless args.size == 2
        if @eval_path == current_path || current_path.start_with?('(eval at ')
          return(
            drop_load_error(
              'cannot infer basepath (autoload_relative called without file context)',
              location: expr.location,
            )
          )
        end

        path = static_load_path(args.last, current_path:)
        feature = find_feature(path, base: File.dirname(current_path), search: false) if path
        return expr.copy(block: nil) unless feature

        body = load_file(feature, require_once: true, location: expr.location)
        block = Prism::BlockNode.new(nil, nil, expr.location, 0, [], nil, body, expr.location, expr.location)
        expr.copy(block:)
      end

      def macro_require(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        # Libraries can use dynamic requires on code paths that Natalie never takes.
        unless compile_time_string?(args.first)
          return drop_load_error('require only supports static paths', location: expr.location)
        end

        name = comptime_string(args.first, path: current_path)
        body = expand_required_feature(name, expr:, current_path:, import_macros: true)
        return body if body
        drop_load_error(
          "cannot load such file #{name} at #{current_path}##{expr.location.start_line}",
          location: expr.location,
        )
      end

      def direct_require_path(name, base:)
        path = find_feature(name, base:, search: true)
        if path&.start_with?(DefaultGems::LIB_DIR + File::SEPARATOR) && resolve_gems? &&
             !name.start_with?('.', File::SEPARATOR)
          # User load paths take precedence even when their suffix differs
          # from that of the shipped file.
          earlier_paths = load_path.take_while { |directory| directory != DefaultGems::LIB_DIR }
          return find_feature(name, base:, search: true, paths: earlier_paths)
        end
        path
      end

      def expand_required_feature(name, expr:, current_path:, import_macros: false)
        path = direct_require_path(name, base: Dir.pwd)
        return load_file(path, require_once: true, location: location(expr), import_macros:) if path
        return load_bundle_setup(expr) if resolve_gems? && %w[bundler/setup bundler/setup.rb].include?(name)
        if @bundle_paths && !name.start_with?('.', File::SEPARATOR)
          feature = name.sub(/\.(?:so|bundle)\z/, '.natext')
          path = find_feature(feature, base: Dir.pwd, search: true, paths: @bundle_paths)
          return load_file(path, require_once: true, location: location(expr), import_macros:) if path
          # Do not fall through to unrelated installed gems.
          return unless DefaultGems.find_feature(feature) || current_path.start_with?(GemResolver::RUBYGEMS_LIB + '/')
        end
        result = resolve_gem_feature(name)
        activate_gem(result, expr:, current_path:, import_macros:) if result
      end

      def load_bundle_setup(expr)
        # Use the real feature identity for require-once semantics, but generate
        # the setup body from the result of running Bundler at compile time.
        path = DefaultGems.find_feature('bundler/setup')
        load_file(path, require_once: true, location: location(expr)) do
          specs = gem_resolver.resolve_bundle
          next 'nil' unless specs

          @bundle_paths = specs.reverse.flat_map { |_, _, _, _, paths, default| default ? [] : paths }.uniq
          entries =
            specs.map do |name, _, gemspec, code, _, default|
              if default
                "Gem::Specification.find_by_name(#{name.dump})"
              else
                "(begin\n#{code}\nend).tap { |s| s.loaded_from = #{gemspec.dump} }"
              end
            end
          "require 'rubygems'\nGem.activate_natalie_bundle([#{entries.join(",\n")}])"
        end
      end

      def macro_gem(expr:, current_path:, **)
        # Evaluated code can have a DSL receiver, e.g. Bundler::Dsl evaluating a Gemfile.
        return expr if @compiler_context[:repl] || @bundle_paths

        args = expr.arguments&.arguments
        return expr unless args&.any? && args.all? { |arg| compile_time_string?(arg) }
        return expr unless resolve_gems?

        name, *requirements = args.map { |arg| string_node_to_string(arg) }
        result = gem_resolver.resolve('gem', name, *requirements) || [nil, nil, [], "Could not find gem #{name}"]
        activate_gem(result, expr:, current_path:)
      end

      def resolve_gems?
        !@compiler_options[:disable_gems] && File.file?(File.join(GemResolver::RUBYGEMS_LIB, 'rubygems.rb'))
      end

      def resolve_gem_feature(name)
        return if name.start_with?('.', File::SEPARATOR) || name.end_with?('.dll', '.jar')
        return unless resolve_gems?

        feature = name.sub(/\.(?:so|bundle)\z/, '.natext')
        gem_resolver.resolve('require', feature)
      end

      def gem_resolver
        @gem_resolver ||=
          @program_cache&.gem_resolver || GemResolver.new(resolution_log: @compiler_context[:rubygems_resolution_log])
      end

      def activate_gem(result, expr:, current_path:, import_macros: false)
        path, name, specs, error = result
        rubygems = File.join(GemResolver::RUBYGEMS_LIB, 'rubygems.rb')
        load_rubygems = load_file(rubygems, require_once: true, location: location(expr))
        source =
          if error
            "raise ::Gem::LoadError, #{error.dump}"
          else
            metadata = specs.map { |_, _, gemspec, code| "[#{gemspec.dump}, (begin\n#{code}\nend)]" }
            "::Gem.activate_natalie_spec(#{name.dump}) { [#{metadata.join(",\n")}] }"
          end
        activation = Natalie::Parser.new(source, current_path).ast.statements.body.first
        sequence = [:compile_time_sequence, load_rubygems, activation]
        sequence << load_file(path, require_once: true, location: location(expr), import_macros:) if path
        sequence
      end

      def macro_require_relative(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        unless compile_time_string?(args.first)
          return drop_load_error('require_relative only supports static paths', location: expr.location)
        end

        name = comptime_string(args.first, path: current_path)
        base = File.dirname(current_path)
        if (full_path = find_feature(name, base:, search: false))
          return load_file(full_path, require_once: true, location: location(expr), import_macros: true)
        end
        drop_load_error(
          "cannot load such file #{name} at #{current_path}##{expr.location.start_line}",
          location: expr.location,
        )
      end

      def macro_load(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        # A dynamic call can dispatch to a Ruby-defined #load.
        path = static_load_path(args.first, current_path:)
        return expr unless path

        full_path = find_full_path(path, base: Dir.pwd, search: true)
        return load_file(full_path, require_once: false, location: location(expr)) if full_path
        drop_load_error("cannot load such file -- #{path}", location: expr.location)
      end

      def macro_binding_eval(expr:, current_path:, **)
        source = expr.arguments.arguments.first
        file = "(eval at #{current_path}:#{expr.start_line})"
        ast = Natalie::Parser.new(string_node_to_string(source), file).ast
        [:binding_eval, expr, ast, file]
      rescue Parser::ParseError
        # An unrelated receiver may accept non-Ruby text.
        expr
      end

      def macro_eval(expr:, current_path:, locals:, **)
        args = expr.arguments&.arguments || []
        node = args.first
        unless args.size == 1 && compile_time_string?(node)
          if @compiler_options[:compile] && @compiler_options.fetch(:compilation_type, 'executable') == 'executable' &&
               !@compiler_options[:defer_runtime_eval_errors]
            raise CompileError,
                  "#{current_path}:#{expr.start_line}: standalone eval requires a single string literal. " \
                    'Run without -c to use runtime eval, or pass --defer-runtime-eval-errors to defer the error.'
          end
          return expr
        end

        source_location = "(eval at #{current_path}:#{node.start_line})"
        begin
          result = Natalie::Parser.new(string_node_to_string(node), source_location, locals: locals)
          ast = result.ast
          # Prism includes the incoming scope in the program's locals. Only
          # names introduced by eval belong to its synthetic block.
          new_locals = ast.locals - locals
          unless new_locals.empty?
            block =
              Prism::BlockNode.new(
                nil,
                nil,
                node.location,
                0,
                new_locals,
                nil,
                ast.statements,
                node.opening_loc,
                node.closing_loc,
              )
            closure = Prism.call_node(receiver: nil, name: :lambda, location: node.location, block: block)
            ast = Prism.call_node(receiver: closure, name: :call, location: node.location)
          end
          ast = [:eval_source, source_location, ast]
          if result.warnings.empty?
            ast
          else
            [:compile_time_warning, result.warnings, source_location, ast]
          end
        rescue Parser::ParseError => e
          drop_error(:SyntaxError, e.message, location: node.location)
        end
      end

      def macro_include_str!(expr:, current_path:, **)
        args = expr.arguments&.arguments || []
        unless args.size == 1 && !expr.block && compile_time_string?(args.first)
          raise CompileError, "#{current_path}:#{expr.start_line}: include_str! expects a string literal"
        end
        name = comptime_string(args.first, path: current_path)
        if (full_path = find_full_path(name, base: File.dirname(current_path), search: false))
          source = File.read(full_path)
          @program_cache&.record(full_path, source)
          Prism.string_node(unescaped: source, location: expr.location)
        else
          raise CompileError, "#{current_path}:#{expr.start_line}: cannot find file #{name}"
        end
      end

      # $LOAD_PATH << some_expression
      # $LOAD_PATH.unshift(some_expression)
      def macro_update_load_path(expr:, current_path:, depth:, **)
        if depth > 1
          if expr.is_a?(::Prism::Node)
            name = expr.receiver.name
          else
            name = expr.receiver[1] # receiver is $(gvar, :$LOAD_PATH)
          end
          return(
            drop_error(
              :LoadError,
              "Cannot manipulate #{name} at runtime (#{current_path}##{expr.location.start_line})",
              location: expr.location,
            )
          )
        end

        @program_cache&.bypass!
        argument = expr.arguments.arguments.first
        path_to_add = static_load_path(argument, current_path:) || compile_load_path(argument, current_path:)
        @compiler_context[:rubygems_cache_changes_load_path] = true if @compiler_context[:rubygems_cache_build]

        unless path_to_add.is_a?(String) && File.directory?(path_to_add)
          raise LoadPathMacroError, "#{path_to_add.inspect} is not a directory"
        end

        if expr.name == :unshift
          load_path.unshift(path_to_add)
        else
          load_path << path_to_add
        end
        Prism.nil_node(location: expr.location)
      end

      def current_dir_call?(node)
        node.type == :call_node && node.name == :__dir__ && !node.receiver && !node.arguments && !node.block
      end

      # Resolve common static load paths without needing a built runtime.
      def static_load_path(expr, current_path:)
        return string_node_to_string(expr) if compile_time_string?(expr)
        if expr&.type == :interpolated_string_node
          return(
            expr
              .parts
              .map do |part|
                next part.unescaped if part.type == :string_node
                return unless part.type == :embedded_statements_node
                body = part.statements&.body
                return unless body&.length == 1 && current_dir_call?(body.first)

                File.dirname(File.expand_path(current_path))
              end
              .join
          )
        end
        return unless expr&.type == :call_node && !expr.block

        arguments = expr.arguments&.arguments
        if expr.name == :+ && current_dir_call?(expr.receiver) && arguments&.length == 1 &&
             compile_time_string?(arguments.first)
          return File.dirname(File.expand_path(current_path)) + string_node_to_string(arguments.first)
        end

        return unless expr.name == :expand_path
        return unless expr.receiver&.type == :constant_read_node && expr.receiver.name == :File

        return unless arguments&.length == 2

        path, base = arguments
        return unless compile_time_string?(path)

        directory =
          if current_dir_call?(base)
            File.dirname(File.expand_path(current_path))
          elsif base.type == :source_file_node
            File.expand_path(current_path)
          else
            return
          end
        File.expand_path(string_node_to_string(path), directory)
      end

      def macro_evalish_string_to_block(expr:, current_path:, depth:, locals:, **)
        args = expr.arguments&.arguments || []
        return expr unless !expr.block && args.size == 1 && compile_time_string?(args.first)

        result = Natalie::Parser.new(string_node_to_string(expr.arguments.child_nodes.first), current_path, locals:)
        block =
          Prism::BlockNode.new(
            result.ast.child_nodes.first,
            nil,
            expr.arguments.location,
            0,
            nil,
            nil,
            [:eval_source, "(eval at #{current_path}:#{expr.start_line})", result.ast.statements],
            expr.arguments.child_nodes.first.opening_loc,
            expr.arguments.child_nodes.first.closing_loc,
          )
        output = expr.copy(arguments: nil, block:)
        output = [:module_eval_string, output] if %i[class_eval module_eval].include?(expr.name)
        output = [
          :compile_time_warning,
          result.warnings,
          "(eval at #{current_path}:#{expr.start_line})",
          output,
        ] unless result.warnings.empty?
        output
      rescue Parser::ParseError => e
        drop_error(:SyntaxError, e.message, location: expr.location)
      end

      # Evaluate just the path expression in a standalone compiled program.
      # Keep the original AST and source path so __dir__ and __FILE__ work.
      # A separate result file keeps any output from the expression out of the path.
      def compile_load_path(expr, current_path:)
        ast = Natalie::Parser.new(<<~RUBY, current_path).ast
          __natalie_load_path__ = nil
          raise TypeError, 'load path must be a String' unless __natalie_load_path__.is_a?(String)
          File.binwrite(ARGV.fetch(0), __natalie_load_path__)
        RUBY
        body = ast.statements.body
        assignment = body.first.copy(value: expr)
        ast = ast.copy(statements: ast.statements.copy(body: [assignment] + body.drop(1)))

        Tempfile.create('natalie-load-path') do |result|
          Tempfile.create('natalie-load-path-program') do |program|
            result.close
            program.close
            compiler =
              Compiler.new(
                ast:,
                path: current_path,
                options: {
                  build: @compiler_options[:build],
                  temporary_output: true,
                  ld_flags: nil,
                },
              )
            compiler.load_path = load_path
            compiler.out_path = program.path
            compiler.compile
            unless system(program.path, result.path)
              raise LoadPathMacroError, "Could not evaluate load path at #{current_path}##{expr.location.start_line}"
            end
            File.binread(result.path)
          end
        end
      end

      def find_feature(name, base:, search:, paths: load_path)
        result = find_feature_with_suffix(name, base:, search:, paths:)
        @compiler_context[:rubygems_feature_lookups]&.push([name, base, search, paths != load_path, result])
        result
      end

      def find_feature_with_suffix(name, base:, search:, paths:)
        EXTENSIONS_TO_TRY.each do |extension|
          path = find_full_path(name + extension, base:, search:, paths:)
          return path if path
        end
        nil
      end

      def feature_file?(path)
        found = File.file?(path)
        @program_cache.probes[path] = found if @program_cache
        found
      end

      def find_full_path(path, base:, search:, paths: load_path)
        if path.start_with?(File::SEPARATOR)
          path = File.expand_path(path)
          path if feature_file?(path)
        elsif path.start_with?('.' + File::SEPARATOR)
          path = File.expand_path(path, base)
          path if feature_file?(path)
        elsif search
          paths
            .map { |directory| File.expand_path(File.join(directory, path)) }
            .detect { |candidate| feature_file?(candidate) }
        else
          path = File.expand_path(path, base)
          path if feature_file?(path)
        end
      end

      def load_file(path, require_once:, location:, import_macros: false)
        if path.end_with?('.cpp')
          raise CompileError,
                "C++ extensions are no longer supported (#{path}); write a Rust extension and require the .rs file"
        end
        return load_rust_file(path) if path =~ /\.rs$/
        return load_c_file(path) if path =~ /\.c$/
        return load_c_extension(path, require_once:, location:) if path.end_with?('.natext')

        raise "Expected an absolute path, but got: #{path.inspect}" unless File.absolute_path?(path)

        unless @required_ruby_files[path]
          use_rubygems_cache if path == RubyGemsCache::ENTRY && require_once
          if @compiler_context.fetch(:precompiled_ruby_files).key?(path)
            @required_ruby_files[path] = LoadedFile.new(path:, instructions: [])
            return :load_file, path, require_once
          end
          code = block_given? ? yield : File.read(path)
          # A generated setup body is validated by replaying Bundler. Track
          # the original file here so its digest matches the on-disk input.
          @program_cache&.record(path, block_given? ? File.binread(path) : code)
          if (digests = @compiler_context[:rubygems_source_digests])
            digests[path] = Digest::SHA256.hexdigest(code)
          end
          parser = Natalie::Parser.new(code, path)
          @required_ruby_files[path] = LoadedFile.new(path: path, ast: parser.ast, encoding: parser.encoding)
        end

        [:load_file, path, require_once, (location.start_line if import_macros)]
      end

      def use_rubygems_cache
        return if @compiler_context[:rubygems_cache_build] || @compiler_options[:disable_gems]
        unless @compiler_options[:build] == 'release' &&
                 @compiler_options.fetch(:compilation_type, 'executable') == 'executable'
          return RubyGemsCache.trace('bypass: requires a release executable')
        end
        # Eval units link the same position-independent file bodies. Only
        # their entry point needs the caller's captured variable layout.
        if @compiler_options[:emit_llvm] || @compiler_options[:debug] || @compiler_options[:keep_source] ||
             @compiler_options[:log_load_error] || @compiler_options[:frozen_string_literal]
          return RubyGemsCache.trace('bypass: incompatible compiler options')
        end

        tracing = ENV['NAT_RUBYGEMS_CACHE_TRACE']
        started = Process.clock_gettime(Process::CLOCK_MONOTONIC) if tracing
        manifest = RubyGemsCache.load
        return unless manifest

        files = manifest.fetch('files')
        if (loaded = files.find { |path| @required_ruby_files.key?(path) })
          return RubyGemsCache.trace("miss: RubyGems file already loaded (#{File.basename(loaded).inspect})")
        end
        lookups = manifest.fetch('lookups')
        lookups.each do |name, base, search, earlier, expected|
          paths = earlier ? load_path.take_while { |path| path != DefaultGems::LIB_DIR } : load_path
          base = Dir.pwd if search
          actual = find_feature_with_suffix(name, base:, search:, paths:)
          next if actual == expected

          return RubyGemsCache.trace("miss: feature lookup changed (#{name.inspect})", expected:, actual:)
        end
        resolutions = manifest.fetch('resolutions')
        replay_started = Process.clock_gettime(Process::CLOCK_MONOTONIC) if tracing
        mismatch = nil
        unless gem_resolver.replay(resolutions) { |name| mismatch = name }
          reason = mismatch ? "gem resolution changed (#{mismatch.inspect})" : 'could not replay gem resolution'
          return RubyGemsCache.trace("miss: #{reason}")
        end
        finished = Process.clock_gettime(Process::CLOCK_MONOTONIC) if tracing

        @compiler_context.fetch(:precompiled_ruby_files).merge!(files.to_h { |path| [path, true] })
        @compiler_context.fetch(:required_c_archives).merge!(manifest.fetch('archives'))
        @program_cache&.inputs&.merge!(manifest.fetch('inputs'))
        @compiler_context[:linked_paths] = manifest.fetch('paths', {})
        @compiler_context[:rubygems_archive] = manifest.fetch('archive')
        @compiler_context[:ld_flags] |= manifest.fetch('flags')
        if tracing
          RubyGemsCache.trace(
            'hit',
            archive: manifest.fetch('archive'),
            ruby_files: files.size,
            feature_lookups: lookups.size,
            recorded_resolutions: resolutions.size,
            validation_ms: ((finished - started) * 1000).round,
            resolution_ms: ((finished - replay_started) * 1000).round,
          )
        end
        warn 'Reusing precompiled RubyGems' if ENV['NAT_VERBOSE'] == '1'
      end

      def load_c_extension(path, require_once:, location:)
        return :load_file, path, require_once if @required_ruby_files[path]

        @program_cache&.record(path, File.binread(path))
        name = File.basename(path, '.natext')
        default_initializer = "nat_cext_init_#{Digest::SHA256.hexdigest(path)}"
        dependencies = {}
        ast = [:init_c_extension, default_initializer, dependencies]
        @required_ruby_files[path] = LoadedFile.new(path: path, ast:)

        source = nil
        archive = nil
        initializer = nil
        link_flags = []
        includes = []
        base = File.dirname(path)
        File
          .foreach(path)
          .with_index(1) do |line, number|
            directive, value = line.strip.split(/\s+/, 2)
            next if directive.nil? || directive.start_with?('#')
            raise CompileError, "#{path}:#{number}: expected a value for #{directive}" if value.nil?

            case directive
            when 'source'
              raise CompileError, "#{path}:#{number}: expected exactly one C source" if source
              source = File.expand_path(value, base)
            when 'include'
              includes << File.expand_path(value, base)
            when 'archive'
              raise CompileError, "#{path}:#{number}: expected exactly one archive" if archive
              archive = File.expand_path(value, base)
            when 'initializer'
              initializer = value
            when 'link'
              link_flags.concat(Shellwords.split(value))
            when 'require'
              dependency = direct_require_path(value, base:)
              if !dependency && @bundle_paths && !value.start_with?('.', File::SEPARATOR)
                dependency = find_feature(value, base:, search: true, paths: @bundle_paths)
              end
              if !dependency && (!@bundle_paths || DefaultGems.find_feature(value))
                dependency = resolve_gem_feature(value)&.first
              end
              unless dependency && (dependency.end_with?('.rb') || dependency.end_with?('.natext'))
                raise CompileError, "#{path}:#{number}: cannot find extension dependency #{value.inspect}"
              end
              load_file(dependency, require_once: true, location: location)
              dependencies[value] = dependency
            else
              raise CompileError, "#{path}:#{number}: unknown extension directive #{directive.inspect}"
            end
          end
        if archive
          if source || !includes.empty? || !archive.end_with?('.a') || !File.file?(archive)
            raise CompileError, "#{path}: expected an existing extension archive"
          end
          unless initializer && /\A[a-zA-Z_]\w*\z/.match?(initializer)
            raise CompileError, "#{path}: archive initializer must be a C identifier"
          end
          ast[1] = initializer
          @compiler_context[:required_c_archives][archive] = link_flags
        elsif !source&.end_with?('.c') || !File.file?(source)
          raise CompileError, "#{path}: missing extension C source #{source.inspect}"
        else
          unless /\A[a-zA-Z_]\w*\z/.match?(name) && initializer.nil? && link_flags.empty?
            raise CompileError, "#{path}: source extension requires a C identifier basename and no archive options"
          end
          @compiler_context[:required_c_extensions][path] = [source, "-DInit_#{name}=#{default_initializer}", includes]
        end
        [:load_file, path, require_once]
      end

      # A Rust extension exports `rust_call!` functions that Ruby code reaches
      # through `rust_call!`. The backend compiles and links the file.
      def load_rust_file(path)
        return Prism.false_node(location: nil) if @compiler_context[:required_rust_files][path]

        @compiler_context[:required_rust_files][path] = File.basename(path, '.rs')
        Prism.true_node(location: nil)
      end

      # A C file holds glue a Rust extension needs, such as code that reads a
      # library's structs. The backend compiles and links it.
      def load_c_file(path)
        return Prism.false_node(location: nil) if @compiler_context[:required_c_files].include?(path)

        @compiler_context[:required_c_files] << path
        Prism.true_node(location: nil)
      end

      def drop_error(exception_class, message, location:, print_warning: false)
        warn(message) if print_warning
        Prism.call_node(
          receiver: nil,
          name: :raise,
          arguments: [
            Prism.constant_read_node(name: exception_class, location: location),
            Prism.string_node(unescaped: message, location: location),
          ],
          location: location,
        )
      end

      def drop_load_error(message, location:)
        drop_error(:LoadError, message, print_warning: @log_load_error, location: location)
      end

      def location(expr)
        case expr
        when ::Prism::Node
          expr.location
        else
          raise "unknown node type: #{expr.inspect}"
        end
      end

      def compile_time_string?(expr)
        expr&.type == :string_node ||
          expr&.type == :interpolated_string_node && expr.parts.all? { |subexpr| subexpr.type == :string_node }
      end

      def string_node_to_string(expr)
        case expr.type
        when :string_node
          return expr.unescaped
        when :interpolated_string_node
          return expr.parts.map(&:unescaped).join if expr.parts.all? { |subexpr| subexpr.type == :string_node }
        end
        raise "Not a compile time string: #{expr.location.slice}"
      end
    end
  end
end
