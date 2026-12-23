module ObjectSpace
  def self.define_finalizer(object, callable = (omitted = true), &block)
    callable = block if omitted
    raise ArgumentError, 'wrong type argument' unless callable.respond_to?(:call)
    raise ArgumentError, "cannot define finalizer for #{object.class}" unless rust_call!('nat_rust_finalizable', object)
    if rust_call!('nat_rust_finalizer_captures_self', object, callable) ||
         (Method === callable && callable.receiver.equal?(object))
      warn 'warning: finalizer references object to be finalized'
    end
    [0, rust_call!('nat_rust_define_finalizer', object, callable)].freeze
  end

  def self.undefine_finalizer(object)
    rust_call!('nat_rust_undefine_finalizer', object)
  end

  def self.run_finalizer(callable, id)
    callable.call(id)
  rescue Exception => error
    warn "warning: Exception in finalizer: #{error.message}" unless $VERBOSE.nil?
  end
  private_class_method :run_finalizer
end
