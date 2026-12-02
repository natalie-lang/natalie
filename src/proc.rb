class Proc
  public :binding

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
