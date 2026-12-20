class Thread
  class SizedQueue < Queue
    def initialize(max)
      rust_call!('nat_rust_queue_initialize', nil, coerce_max(max))
    end

    def max=(max)
      rust_call!('nat_rust_queue_set_max', coerce_max(max))
      max
    end

    private

    def coerce_max(max)
      max =
        case max
        when Integer
          max
        when Float
          max.to_i
        when NilClass, TrueClass, FalseClass
          raise TypeError, "no implicit conversion from #{max.inspect} to integer"
        else
          raise TypeError, "no implicit conversion of #{max.class} into Integer" unless max.respond_to?(:to_int)
          coerced = max.to_int
          unless coerced.is_a?(Integer)
            raise TypeError, "can't convert #{max.class} to Integer (#{max.class}#to_int gives #{coerced.class})"
          end
          coerced
        end
      raise ArgumentError, 'queue size must be positive' if max <= 0
      max
    end
  end
end

SizedQueue = Thread::SizedQueue
