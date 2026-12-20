class Thread
  class Queue
    def initialize(enum = nil)
      unless enum.nil? || enum.is_a?(Array)
        raise TypeError, "can't convert #{enum.class} into Array" unless enum.respond_to?(:to_a)
        values = enum.to_a
        unless values.is_a?(Array)
          raise TypeError, "can't convert #{enum.class} into Array (#{enum.class}#to_a gives #{values.class})"
        end
        enum = values
      end
      rust_call!('nat_rust_queue_initialize', enum)
    end

    def freeze
      raise TypeError, "cannot freeze #{self}"
    end
  end
end

Queue = Thread::Queue
