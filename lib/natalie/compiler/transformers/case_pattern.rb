module Natalie
  class Compiler
    module Transformers
      class CasePattern
        def initialize(location, temporary:, raise_missing: false)
          @location = location
          @temporary = temporary
          @raise_missing = raise_missing
        end

        def match(pattern, value, deconstructed: nil)
          case pattern
          when Prism::LocalVariableTargetNode
            return statements(write(pattern.name, value, depth: pattern.depth), Prism.true_node(location: @location))
          when Prism::ArrayPatternNode
            return array_pattern(pattern, value, deconstructed:)
          when Prism::AlternationPatternNode
            # A missing key in one alternative must still allow the next one.
            alternative = @raise_missing ? self.class.new(@location, temporary: @temporary) : self
            left = alternative.match(pattern.left, value, deconstructed:)
            right = alternative.match(pattern.right, value, deconstructed:)
            return Prism.or_node(location: @location, left:, right:)
          when Prism::CapturePatternNode
            return all(match(pattern.value, value, deconstructed:), match(pattern.target, value))
          when Prism::PinnedExpressionNode
            pattern = pattern.expression
          when Prism::PinnedVariableNode
            pattern = pattern.variable
          when Prism::HashPatternNode
            return hash_pattern(pattern, value)
          when Prism::FindPatternNode
            raise CompileError, "transform_case_match_node does not support #{pattern.type}"
          end

          call(pattern, :===, value)
        end

        def read(name)
          Prism::LocalVariableReadNode.new(nil, nil, @location, 0, name, 0)
        end

        private

        def hash_pattern(pattern, value)
          name = @temporary.call
          hash = read(name)
          keys = pattern.elements.map(&:key)
          exact = pattern.rest.is_a?(Prism::NoKeywordsParameterNode)
          rest = pattern.rest.value if pattern.rest.is_a?(Prism::AssocSplatNode)
          requested =
            if exact || rest || (keys.empty? && !pattern.rest)
              Prism.nil_node(location: @location)
            else
              Prism.array_node(location: @location, elements: keys)
            end
          tests = []
          tests << call(pattern.constant, :===, value) if pattern.constant
          tests << call(
            value,
            :respond_to?,
            Prism::SymbolNode.new(nil, nil, @location, 0, nil, nil, nil, 'deconstruct_keys'),
          )
          tests << statements(
            write(name, call(value, :deconstruct_keys, requested)),
            checked_deconstruction(hash, :Hash, :deconstruct_keys),
          )
          tests << call(hash, :empty?) if keys.empty? && !pattern.rest
          keys.each do |key|
            present = call(hash, :key?, key)
            if @raise_missing
              klass =
                Prism::ConstantPathNode.new(nil, nil, @location, 0, nil, :NoMatchingPatternKeyError, nil, @location)
              error = call(klass, :__missing_key__, hash, key)
              present = branch(present, Prism.true_node(location: @location), call(nil, :raise, error))
            end
            tests << present
          end
          pattern.elements.each do |element|
            target = element.value
            target = target.value if target.is_a?(Prism::ImplicitNode)
            tests << match_element(target, call(hash, :[], element.key))
          end
          tests << call(call(hash, :size), :==, integer(keys.size)) if exact
          tests << match(rest, call(hash, :except, *keys)) if rest
          all(*tests)
        end

        def array_pattern(pattern, value, deconstructed:)
          array_name = deconstructed || @temporary.call
          array = read(array_name)
          tests = []
          tests << call(pattern.constant, :===, value) if pattern.constant
          initialize_array =
            branch(
              call(value, :respond_to?, Prism::SymbolNode.new(nil, nil, @location, 0, nil, nil, nil, 'deconstruct')),
              statements(
                write(array_name, call(value, :deconstruct)),
                checked_deconstruction(array, :Array, :deconstruct),
              ),
              write(array_name, Prism.false_node(location: @location)),
            )
          tests << (deconstructed ? branch(call(array, :nil?), initialize_array, array) : initialize_array)

          length = call(array, :length)
          minimum = pattern.requireds.length + pattern.posts.length
          tests << call(length, pattern.rest ? :>= : :==, integer(minimum))
          pattern.requireds.each_with_index do |element, index|
            tests << match_element(element, call(array, :[], integer(index)))
          end
          if pattern.rest.is_a?(Prism::SplatNode) && pattern.rest.expression
            count = call(length, :-, integer(minimum))
            tests << match(pattern.rest.expression, call(array, :[], integer(pattern.requireds.length), count))
          end
          pattern.posts.each_with_index do |element, index|
            tests << match_element(element, call(array, :[], integer(index - pattern.posts.length)))
          end
          all(*tests)
        end

        def match_element(pattern, element)
          name = @temporary.call
          statements(write(name, element), match(pattern, read(name)))
        end

        def checked_deconstruction(value, type, method)
          expected = Prism::ConstantPathNode.new(nil, nil, @location, 0, nil, type, nil, @location)
          type_error = Prism::ConstantPathNode.new(nil, nil, @location, 0, nil, :TypeError, nil, @location)
          message = Prism.string_node(unescaped: "#{method} must return #{type}", location: @location)
          branch(call(expected, :===, value), value, call(nil, :raise, type_error, message))
        end

        def all(*tests)
          tests.reduce { |left, right| Prism::AndNode.new(nil, nil, @location, 0, left, right, nil) }
        end

        def branch(predicate, yes, no)
          alternative = Prism::ElseNode.new(nil, nil, @location, 0, nil, statements(no), nil)
          Prism::IfNode.new(nil, nil, @location, 0, nil, predicate, nil, statements(yes), alternative, nil)
        end

        def statements(*body)
          Prism::StatementsNode.new(nil, nil, @location, 0, body)
        end

        def write(name, value, depth: 0)
          Prism::LocalVariableWriteNode.new(nil, nil, @location, 0, name, depth, nil, value, nil)
        end

        def call(receiver, name, *arguments)
          Prism.call_node(receiver:, name:, location: @location, arguments:)
        end

        def integer(value)
          Prism::IntegerNode.new(nil, nil, @location, 0, value)
        end
      end
    end
  end
end
