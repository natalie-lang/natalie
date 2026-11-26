require 'natalie/inline'
require 'fiddle.rs'

__ld_flags__ '-ldl'

class Fiddle
  class DLError < StandardError
  end

  TYPE_VOID = :void
  TYPE_VOIDP = :voidp

  class << self
    def dlopen(path) = Handle.new(path)
  end

  class Handle
    __rust_call__('nat_rust_fiddle_native_class')

    def initialize(path)
      raise TypeError, "wrong argument type #{path.class} (expected String)" unless path.is_a?(String)

      error = __rust_call__('nat_rust_fiddle_handle_open', path)
      raise DLError, error if error
    end

    def [](name)
      raise TypeError, "wrong argument type #{name.class} (expected String)" unless name.is_a?(String)

      __rust_call__('nat_rust_fiddle_handle_symbol', name)
    end
  end

  class Pointer
    __rust_call__('nat_rust_fiddle_native_class')

    def to_s(length = nil)
      unless length.nil? || length.is_a?(Integer)
        raise TypeError, "no implicit conversion of #{length.class} into Integer"
      end

      __rust_call__('nat_rust_fiddle_pointer_to_s', length)
    end
  end

  class Function
    def initialize(symbol, arg_types, return_type)
      @symbol = symbol
      @arg_types = arg_types
      @return_type = return_type
    end

    # Only the signatures Natalie's REPL needs are supported.
    def call(*args)
      if args.size != @arg_types.size
        raise ArgumentError, "wrong number of arguments (given #{args.size}, expected #{@arg_types.size})"
      end

      case [@return_type, @arg_types]
      when [:void, []]
        __rust_call__('nat_rust_fiddle_call_pointer', @symbol, nil)
        nil
      when [:voidp, []]
        result = __rust_call__('nat_rust_fiddle_call_pointer', @symbol, nil)
        __rust_call__('nat_rust_fiddle_pointer_set', Pointer.allocate, result)
      when [:voidp, [:voidp]]
        argument = args.first
        address =
          if argument.is_a?(Pointer)
            __rust_call__('nat_rust_fiddle_pointer_address_of', argument)
          else
            __rust_call__('nat_rust_fiddle_object_address', argument)
          end
        result = __rust_call__('nat_rust_fiddle_call_pointer', @symbol, address)
        __rust_call__('nat_rust_fiddle_pointer_set', Pointer.allocate, result)
      else
        raise NoMethodError, "Fiddle: no method for #{@return_type} with arguments #{@arg_types.inspect}"
      end
    end
  end
end
