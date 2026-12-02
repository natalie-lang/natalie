class Module
  private

  def extended(object)
    nil
  end

  public

  def ruby2_keywords(name)
    name = name.to_sym if name.is_a?(String)
    raise TypeError, "#{name.inspect} is not a symbol nor a string" unless name.is_a?(Symbol)

    original = instance_method(name)
    undef_method(name)
    define_method(name) do |*args, **kwargs, &block|
      args << Hash.ruby2_keywords_hash(kwargs) unless kwargs.empty?
      original.bind_call(self, *args, &block)
    end
    nil
  end
end
