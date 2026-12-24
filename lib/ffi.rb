require 'ffi_support.c'
require 'ffi.rs'

ld_flags! '-lffi -ldl'

module FFI
  class NotFoundError < LoadError
  end

  class Enum
    attr_reader :symbol_map

    def initialize(values)
      @symbol_map = {}
      i = 0
      while i < values.size
        name = values[i]
        raise TypeError, "expected Symbol, got #{enum_name.class}" unless name.is_a?(Symbol)
        i += 1
        value =
          if values[i].is_a?(Integer)
            i += 1
            values[i - 1]
          elsif !@symbol_map.empty?
            @symbol_map.values.last + 1
          else
            0
          end
        @symbol_map[name] = value
      end
      @symbol_map.freeze
    end

    alias to_h symbol_map
    alias to_hash symbol_map

    def symbols
      @symbol_map.keys
    end

    # NATFIXME: What is this second argument?
    def from_native(native, _)
      @symbol_map.invert.fetch(native, native)
    end

    # NATFIXME: What is this second argument?
    def to_native(symbol, _)
      @symbol_map.fetch(symbol) do
        raise ArgumentError, "invalid enum value, #{symbol.inspect}" unless symbol.is_a?(Integer)
        symbol
      end
    end
  end

  module Library
    CURRENT_PROCESS = Object.new.freeze
    LIBC = rust_call!('nat_rust_ffi_libc_name')

    # Tries each name (and, like ruby-ffi, the name with the shared library
    # extension and a "lib" prefix), and follows GNU ld scripts to the
    # library they name.
    def ffi_lib(names)
      extension = ".#{RbConfig::CONFIG['SOEXT']}"
      open =
        lambda do |name|
          unless name.is_a?(String) || name.equal?(CURRENT_PROCESS)
            raise TypeError, "wrong argument type #{name.class} (expected String)"
          end

          library = FFI::DynamicLibrary.allocate
          result = rust_call!('nat_rust_ffi_library_open', library, name.equal?(CURRENT_PROCESS) ? nil : name)
          next library, nil if result == true

          next nil, result if name.equal?(CURRENT_PROCESS)
          if (script = result[/\A(.+): invalid ELF header/, 1])
            target =
              begin
                File.read(script)[%r{GROUP\s*\(\s*(/\S+)}, 1]
              rescue StandardError
                nil
              end
            next target ? open.(target) : [nil, result]
          end
          next open.("#{name}#{extension}") if !name.start_with?('/') && !name.end_with?(extension)
          next open.("lib#{name}") if !name.start_with?('/') && !name.start_with?('lib')

          [nil, result]
        end

      library = nil
      opened_name = nil
      errors = []
      Array(names).each do |name|
        library, error = open.(name)
        if library
          opened_name = name
          break
        end
        errors << "Could not open library '#{name}': #{error}."
      end
      raise LoadError, errors.join("\n") unless library

      library.instance_variable_set(:@name, opened_name)
      (@ffi_libs ||= []) << library
      nil
    end

    def attach_function(name, arg_types, return_type)
      name = name.is_a?(Symbol) ? name : name.to_str.to_sym
      raise TypeError, "wrong argument type #{arg_types.class} (expected Array)" unless arg_types.is_a?(Array)

      codes = {
        void: 0,
        bool: 1,
        char: 2,
        int8: 14,
        int8_t: 14,
        double: 3,
        int: 4,
        uint: 5,
        uint32: 15,
        uint32_t: 15,
        ulong: 6,
        ulong_long: 7,
        pointer: 8,
        size_t: 9,
        int64: 10,
        string: 11,
      }
      typedefs = @ffi_typedefs || {}
      enums = @ffi_enums || {}
      resolve =
        lambda do |type|
          next 12 if type.is_a?(FFI::Enum)
          raise TypeError, "wrong argument type #{type.class} (expected Symbol)" unless type.is_a?(Symbol)
          next codes[type] if codes.key?(type)
          next 13 if typedefs.key?(type)
          next 12 if enums.key?(type)

          raise TypeError, "unable to resolve type '#{type}'"
        end
      arg_codes = arg_types.map(&resolve)
      return_code = resolve.(return_type)

      library = @ffi_libs.first
      function = FFI::Function.allocate
      status = rust_call!('nat_rust_ffi_function_attach', function, library, name.to_s, arg_codes, return_code)
      if status == 1 || status == 2
        message = "Function '#{name}' not found in [#{library.name}]"
        message += ' (unknown error)' if status == 2
        raise FFI::NotFoundError, message
      end
      raise LoadError, "There was an error preparing the FFI call data structure: #{-status}" if status < 0

      enum_for = ->(type) { type.is_a?(FFI::Enum) ? type : enums[type] }
      define_singleton_method(name) do |*args|
        unless args.size == arg_types.size
          raise ArgumentError, "wrong number of arguments (given #{args.size}, expected #{arg_types.size})"
        end

        values =
          args.each_with_index.map do |value, index|
            case arg_codes[index]
            when 8
              if value.is_a?(FFI::Pointer)
                value.address
              elsif value.is_a?(String) || value.nil?
                value
              else
                raise ArgumentError, "Expected Pointer but got #{value.inspect} for arg #{index}"
              end
            when 1
              unless value == true || value == false
                raise TypeError, 'wrong argument type (expected a boolean parameter)'
              end

              value
            when 12
              Integer(enum_for.(arg_types[index]).to_native(value, nil))
            when 13
              raise StandardError,
                    "I don't yet know how to handle argument type #{arg_types[index].inspect} (arg #{index})"
            else
              value
            end
          end
        result = rust_call!('nat_rust_ffi_function_call', function, values)
        case return_code
        when 8
          FFI::Pointer.new(:pointer, result)
        when 12
          enum_for.(return_type).from_native(result, nil)
        when 13
          raise StandardError, "I don't yet know how to handle return type #{return_type.inspect}"
        else
          result
        end
      end
      nil
    end

    def callback(name, param_types, return_type)
      @ffi_typedefs ||= {}
      @ffi_typedefs[name] = FFI::FunctionType.new(param_types, return_type)
    end

    def enum(*args)
      if args.size == 2 && args[0].is_a?(Symbol) && args[1].is_a?(Array)
        name, values = args
        @ffi_enums ||= {}
        @ffi_enums[name] = FFI::Enum.new(values)
      else
        FFI::Enum.new(args)
      end
    end
  end

  class FunctionType
    def initialize(param_types, return_type)
      @param_types = param_types
      @return_type = return_type
    end

    attr_reader :param_types, :return_type
  end

  class DynamicLibrary
    rust_call!('nat_rust_ffi_native_class')

    attr_reader :name
  end

  class Function
    rust_call!('nat_rust_ffi_native_class')
  end

  class AbstractMemory
    def put_int8(offset, value) = rust_call!('nat_rust_ffi_pointer_put_int8', offset, value)
    alias put_char put_int8
  end

  class Pointer < AbstractMemory
    rust_call!('nat_rust_ffi_native_class')

    def initialize(type_or_address, address = nil)
      if address.nil?
        address = type_or_address
        @type_size = 1
      else
        unless type_or_address == :pointer
          raise NotImplementedError,
                "I don't yet know how to handle type #{type_or_address.inspect} in FFI::Pointer.new"
        end

        @type_size = 8
      end
      rust_call!('nat_rust_ffi_pointer_initialize', address)
    end

    def address = rust_call!('nat_rust_ffi_pointer_address')
    def autorelease? = rust_call!('nat_rust_ffi_pointer_autorelease')

    def autorelease=(enabled)
      rust_call!('nat_rust_ffi_pointer_set_autorelease', enabled)
    end

    def free = rust_call!('nat_rust_ffi_pointer_free')
    def read_string(length = nil) = rust_call!('nat_rust_ffi_pointer_read_string', length)
    def to_obj = rust_call!('nat_rust_ffi_pointer_to_obj')

    def write_string(string, length = nil)
      raise TypeError, "wrong argument type #{string.class} (expected String)" unless string.is_a?(String)

      rust_call!('nat_rust_ffi_pointer_write_string', string, length)
    end

    class << self
      def from_env
        new(rust_call!('nat_rust_ffi_caller_env'))
      end

      def new_env
        new(rust_call!('nat_rust_ffi_new_env'))
      end

      def new_value
        new(rust_call!('nat_rust_ffi_new_value'))
      end
    end

    attr_reader :type_size

    def null?
      address == 0
    end

    def ==(other)
      case other
      when nil
        null?
      when Pointer
        address == other.address
      else
        false
      end
    end
  end

  class MemoryPointer < Pointer
    def initialize(size, count = 1, clear = false)
      if size.is_a?(Symbol)
        size =
          case size
          when :char, :uchar, :int8, :uint8
            1
          when :short, :ushort, :int16, :uint16
            2
          when :int32, :uint32, :float, :int, :uint
            4
          when :int64, :uint64, :long_long, :ulong_long, :double, :long, :ulong, :pointer
            8
          else
            raise TypeError, "unknown size argument for FFI#initialize: #{size.inspect}"
          end
      end
      @size = size * count
      super(:pointer, rust_call!('nat_rust_ffi_allocate', @size, clear))
      @type_size = size
      self.autorelease = true
      yield self if block_given?
    end

    def inspect = "#<FFI::MemoryPointer address=0x#{address.to_s(16)} size=#{@size}>"
  end
end

class Object
  def to_ptr = FFI::Pointer.new(rust_call!('nat_rust_ffi_object_address'))
end
