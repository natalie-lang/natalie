module Natalie
  class MacroCall
    attr_reader :path

    def initialize(arguments, path:)
      @path = path
      @arguments = arguments
    end

    def literal_string(index)
      if index.is_a?(Integer) && index >= 0 && (argument = @arguments[index])
        return argument
      end

      raise ArgumentError, "argument #{index.inspect} must be a string literal"
    end

    # Supply all external file inputs (absolute paths and contents) only
    # when the expansion is deterministic given those files and arguments.
    def expand_ruby(source, locals: [], inputs: nil)
      [source, locals, inputs]
    end
  end
end
