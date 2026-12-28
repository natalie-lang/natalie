class Proc
  def <<(other)
    raise TypeError, 'callable object is expected' unless other.respond_to?(:call)

    composed = self
    if other.is_a?(Proc) && other.lambda?
      lambda { |*args, &block| composed.call(other.call(*args, &block)) }
    else
      proc { |*args, &block| composed.call(other.call(*args, &block)) }
    end
  end

  def >>(other)
    raise TypeError, 'callable object is expected' unless other.respond_to?(:call)

    composed = self
    if lambda?
      lambda { |*args, &block| other.call(composed.call(*args, &block)) }
    else
      proc { |*args, &block| other.call(composed.call(*args, &block)) }
    end
  end
end

module Ruby
  class SourceRange
    attr_reader :path, :absolute_path, :start_line, :start_column, :end_line, :end_column

    def initialize(path, absolute_path, start_line, start_column, end_line, end_column)
      @path = path.freeze
      @absolute_path = absolute_path&.freeze
      @start_line = start_line
      @start_column = start_column
      @end_line = end_line
      @end_column = end_column
    end

    class << self
      alias build new
      private :build
      undef_method :new

      def allocate
        raise TypeError, 'allocator undefined for Ruby::SourceRange'
      end
    end

    def initialize_copy(other)
      raise TypeError, 'allocator undefined for Ruby::SourceRange'
    end

    def inspect
      "#<Ruby::SourceRange #{@absolute_path || @path}:(#{@start_line},#{@start_column})-(#{@end_line},#{@end_column})>"
    end
  end
end
