module Natalie
  class Compiler
    module Transformers
      class CasePattern
        def initialize(location, temporary:)
          @location = location
          @temporary = temporary
        end

        def match(pattern, value, deconstructed: nil)
          case pattern
          when Prism::LocalVariableTargetNode
            return statements(write(pattern.name, value, depth: pattern.depth), Prism.true_node(location: @location))
          when Prism::ArrayPatternNode
            return array_pattern(pattern, value, deconstructed:)
          when Prism::AlternationPatternNode
            left = match(pattern.left, value, deconstructed:)
            right = match(pattern.right, value, deconstructed:)
            return Prism.or_node(location: @location, left:, right:)
          when Prism::CapturePatternNode
            return all(match(pattern.value, value, deconstructed:), match(pattern.target, value))
          when Prism::PinnedExpressionNode
            pattern = pattern.expression
          when Prism::PinnedVariableNode
            pattern = pattern.variable
          when Prism::HashPatternNode, Prism::FindPatternNode
            raise CompileError, "transform_case_match_node does not support #{pattern.type}"
          end

          call(pattern, :===, value)
        end

        def read(name)
          Prism::LocalVariableReadNode.new(nil, nil, @location, 0, name, 0)
        end

        private

        def array_pattern(pattern, value, deconstructed:)
          array_name = deconstructed || @temporary.call
          array = read(array_name)
          tests = []
          tests << call(pattern.constant, :===, value) if pattern.constant
          initialize_array =
            branch(
              call(value, :respond_to?, Prism::SymbolNode.new(nil, nil, @location, 0, nil, nil, nil, 'deconstruct')),
              statements(write(array_name, call(value, :deconstruct)), checked_array(array)),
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

        def checked_array(value)
          array_class = Prism::ConstantPathNode.new(nil, nil, @location, 0, nil, :Array, nil, @location)
          type_error = Prism::ConstantPathNode.new(nil, nil, @location, 0, nil, :TypeError, nil, @location)
          message = Prism.string_node(unescaped: 'deconstruct must return Array', location: @location)
          branch(call(array_class, :===, value), value, call(nil, :raise, type_error, message))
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
