class IO
  class Buffer
    class AccessError < RuntimeError
    end

    class AllocationError < RuntimeError
    end

    class InvalidatedError < RuntimeError
    end

    class LockedError < RuntimeError
    end

    class MaskError < ArgumentError
    end

    EXTERNAL = 1
    INTERNAL = 2
    MAPPED = 4
    SHARED = 8
    LOCKED = 32
    PRIVATE = 64
    READONLY = 128
    FLAGS_MASK = EXTERNAL | INTERNAL | MAPPED | SHARED | LOCKED | PRIVATE | READONLY
    private_constant :FLAGS_MASK

    LITTLE_ENDIAN = 4
    BIG_ENDIAN = 8
    NETWORK_ENDIAN = BIG_ENDIAN
    HOST_ENDIAN = __buffer(1) ? LITTLE_ENDIAN : BIG_ENDIAN
    PAGE_SIZE = __buffer(0)
    default_size = ENV['RUBY_IO_BUFFER_DEFAULT_SIZE'].to_i
    DEFAULT_SIZE = default_size > 0 ? default_size : [64 * 1024, PAGE_SIZE].max

    # Keep these operation numbers in sync with BufferOperation in
    # src/io_buffer_object.rs.
    module Operation
      PAGE_SIZE = 0
      HOST_LITTLE_ENDIAN = 1
      SIZE = 2
      FLAGS = 3
      SET_FLAGS = 4
      NULL = 5
      VALID = 6
      ALLOCATE = 7
      RELEASE = 8
      RESIZE = 9
      TRANSFER_TO = 10
      SLICE_INTO = 11
      ATTACH_STRING = 12
      MAP = 13
      GET_STRING = 14
      SET_STRING = 15
      INVERT_INTO = 16
      MASK_INTO = 17
      COPY = 18
      CLEAR = 19
      TRANSFER = 20
      TO_BINARY_STRING = 21
    end
    private_constant :Operation

    TYPES = {
      U8: ['C', 1],
      S8: ['c', 1],
      u16: ['S<', 2],
      U16: ['S>', 2],
      s16: ['s<', 2],
      S16: ['s>', 2],
      u32: ['L<', 4],
      U32: ['L>', 4],
      s32: ['l<', 4],
      S32: ['l>', 4],
      u64: ['Q<', 8],
      U64: ['Q>', 8],
      s64: ['q<', 8],
      S64: ['q>', 8],
      f32: ['e', 4],
      F32: ['g', 4],
      f64: ['E', 8],
      F64: ['G', 8],
    }.freeze
    private_constant :TYPES

    module Arguments
      module_function

      def non_negative(value, message)
        raise TypeError, 'not an Integer' unless value.is_a?(Integer)
        raise ArgumentError, message if value.negative?
        raise RangeError, "bignum too big to convert into `long'" if value.bit_length > 63
        value
      end

      def integer(value)
        return value if value.is_a?(Integer)
        type_error(value, 'Integer') unless value.respond_to?(:to_int)
        value.to_int
      end

      def size(value) = non_negative(value, "Size can't be negative!")
      def flags(value) = non_negative(value, "Flags can't be negative!") & FLAGS_MASK
      def offset(value) = non_negative(value, "Offset can't be negative!")
      def length(value) = non_negative(value, "Length can't be negative!")
      def default_flags(size) = size >= PAGE_SIZE ? MAPPED : INTERNAL

      def type_error(value, expected)
        raise TypeError, "no implicit conversion from nil to #{expected.downcase}" if value.nil?
        raise TypeError, "no implicit conversion of #{value.class} into #{expected}"
      end

      def file_descriptor(io)
        file = IO.try_convert(io)
        raise TypeError, "wrong argument type #{io.class} (expected IO)" if file.nil?
        file.fileno
      end

      def type(name)
        name =
          case name
          when Symbol
            name
          when String
            name.to_sym
          else
            raise TypeError, "#{name.inspect} is not a symbol nor a string"
          end
        TYPES.fetch(name) { raise ArgumentError, 'Invalid type name!' }
      end
    end
    private_constant :Arguments

    class << self
      private :__buffer

      def for(string)
        Arguments.type_error(string, 'String') unless string.is_a?(String)
        buffer = allocate
        unless block_given?
          buffer.__send__(:__buffer, Operation::ATTACH_STRING, string.dup.freeze, EXTERNAL | READONLY)
          return buffer
        end
        buffer.__send__(:__buffer, Operation::ATTACH_STRING, string, string.frozen? ? EXTERNAL | READONLY : EXTERNAL)
        begin
          yield buffer
        ensure
          buffer.__send__(:__buffer, Operation::RELEASE)
        end
      end

      def string(length)
        raise LocalJumpError, 'no block given' unless block_given?
        size = Arguments.non_negative(length, 'negative string size (or size too big)')
        string = "\0".b * size
        buffer = allocate
        buffer.__send__(:__buffer, Operation::ATTACH_STRING, string, EXTERNAL)
        begin
          yield buffer
        ensure
          buffer.__send__(:__buffer, Operation::RELEASE)
        end
        string
      end

      def map(io, *args)
        raise ArgumentError, "wrong number of arguments (given #{args.size + 1}, expected 1..4)" if args.size > 3
        fd = Arguments.file_descriptor(io)
        file_size = IO.try_convert(io).stat.size
        raise ArgumentError, 'Invalid negative or zero file size!' if file_size <= 0

        size = args[0]
        if size.nil?
          size = file_size
          size_given = false
        else
          size = Arguments.size(size)
          raise ArgumentError, "Size can't be zero!" if size.zero?
          raise ArgumentError, "Size can't be larger than file size!" if size > file_size
          size_given = true
        end

        offset = 0
        if args.size > 1
          offset = args[1]
          offset = Arguments.integer(offset)
          raise ArgumentError, "Offset can't be negative!" if offset.negative?
          raise ArgumentError, 'Offset too large!' if offset >= file_size
          if !size_given
            size = file_size - offset
          elsif file_size - offset < size
            raise ArgumentError, 'Offset too large!'
          end
        end

        requested = args.size > 2 ? Arguments.flags(args[2]) : 0
        flags = MAPPED | (requested & READONLY)
        flags |= requested & PRIVATE != 0 ? PRIVATE : EXTERNAL | SHARED
        buffer = allocate
        buffer.__send__(:__buffer, Operation::MAP, fd, size, offset, flags)
      end
    end

    def initialize(*args)
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..2)" if args.size > 2
      size = args.empty? ? self.class::DEFAULT_SIZE : Arguments.size(args[0])
      flags = args.size > 1 ? Arguments.flags(args[1]) : Arguments.default_flags(size)
      raise AllocationError, 'Could not allocate buffer!' unless __buffer(Operation::ALLOCATE, size, flags)
    end
    private :initialize

    def size = __buffer(Operation::SIZE)
    def null? = __buffer(Operation::NULL)
    def empty? = size.zero?
    def valid? = __buffer(Operation::VALID)
    def external? = __flag?(EXTERNAL)
    def internal? = __flag?(INTERNAL)
    def mapped? = __flag?(MAPPED)
    def shared? = __flag?(SHARED)
    def locked? = __flag?(LOCKED)
    def private? = __flag?(PRIVATE)
    def readonly? = __flag?(READONLY)

    def free
      raise LockedError, 'Buffer is locked!' if locked?
      __buffer(Operation::RELEASE)
    end

    def resize(new_size)
      raise LockedError, 'Cannot resize locked buffer!' if locked?
      new_size = Arguments.size(new_size)
      if null?
        return self if new_size.zero?
        __allocate(new_size, Arguments.default_flags(new_size))
        return self
      end
      raise AccessError, 'Cannot resize external buffer!' if external?
      return __buffer(Operation::RELEASE) if new_size.zero?

      flags =
        if internal?
          INTERNAL
        elsif mapped? && RUBY_PLATFORM.include?('linux')
          MAPPED
        else
          Arguments.default_flags(new_size)
        end
      raise AllocationError, 'Could not allocate buffer!' unless __buffer(Operation::RESIZE, new_size, flags)
      self
    end

    def transfer
      raise LockedError, 'Cannot transfer ownership of locked buffer!' if locked?
      __buffer(Operation::TRANSFER_TO, self.class.allocate)
    end

    def locked
      raise LocalJumpError, 'no block given' unless block_given?
      raise LockedError, 'Buffer already locked!' if locked?
      __buffer(Operation::SET_FLAGS, __buffer(Operation::FLAGS) | LOCKED)
      begin
        yield self
      ensure
        __buffer(Operation::SET_FLAGS, __buffer(Operation::FLAGS) & ~LOCKED)
      end
    end

    def slice(*args)
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..2)" if args.size > 2
      offset, length = __span(args[0, 2])
      raise ArgumentError, 'Specified offset+length exceeds source size!' if offset + length > size
      __buffer(Operation::SLICE_INTO, self.class.allocate, offset, length)
    end

    def to_s = __buffer(Operation::TO_BINARY_STRING, Encoding::BINARY)

    def get_string(*args)
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..3)" if args.size > 3
      __assert_valid
      offset, length = __span(args[0, 2])
      raise AccessError, 'Specified offset+length exceeds source size!' if offset + length > size
      encoding = args[2].nil? ? Encoding::BINARY : Encoding.find(args[2])
      __buffer(Operation::GET_STRING, offset, length, encoding)
    end

    def set_string(source, *args)
      raise ArgumentError, "wrong number of arguments (given #{args.size + 1}, expected 1..4)" if args.size > 3
      __assert_writable
      __assert_valid
      Arguments.type_error(source, 'String') unless source.is_a?(String)
      offset = args.empty? ? 0 : Arguments.offset(args[0])
      source_offset = args.size > 2 ? Arguments.offset(args[2]) : 0
      max_length = [source.bytesize - source_offset, 0].max
      length = args.size > 1 ? [Arguments.length(args[1]), max_length].min : max_length
      raise AccessError, 'Specified offset+length exceeds target size!' if offset + length > size
      __buffer(Operation::SET_STRING, source, offset, length, source_offset)
    end

    def get_value(type, offset)
      __assert_valid
      format, width = Arguments.type(type)
      offset = Arguments.offset(offset)
      if offset + width > size
        raise ArgumentError, "Type extends beyond end of buffer! (offset=#{offset} > size=#{size})"
      end
      get_string(offset, width).unpack1(format)
    end

    def set_value(type, offset, value)
      __assert_writable
      __assert_valid
      format, width = Arguments.type(type)
      offset = Arguments.offset(offset)
      if offset + width > size
        raise ArgumentError, "Type extends beyond end of buffer! (offset=#{offset} > size=#{size})"
      end
      set_string([value].pack(format), offset)
      offset + width
    end

    def copy(source, *args)
      raise ArgumentError, "wrong number of arguments (given #{args.size + 1}, expected 1..4)" if args.size > 3
      __assert_writable
      __assert_valid
      source = __buffer_argument(source)
      source.__send__(:__assert_valid)
      offset = args.empty? ? 0 : Arguments.offset(args[0])
      source_offset = args.size > 2 ? Arguments.offset(args[2]) : 0
      raise ArgumentError, 'The given source offset is bigger than the source itself!' if source_offset > source.size
      length = args[1].nil? ? source.size - source_offset : Arguments.length(args[1])
      raise AccessError, 'Specified offset+length exceeds source size!' if source_offset + length > source.size
      raise AccessError, 'Specified offset+length exceeds target size!' if offset + length > size
      __buffer(Operation::COPY, source, offset, length, source_offset)
    end

    def clear(*args)
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..3)" if args.size > 3
      __assert_writable
      __assert_valid
      fill = args.empty? ? 0 : Arguments.non_negative(args[0], "Value can't be negative!") & 0xff
      offset, length = __span(args[1, 2])
      raise AccessError, 'Specified offset+length exceeds buffer size!' if offset + length > size
      __buffer(Operation::CLEAR, fill, offset, length)
    end

    def read(io, *args) = __transfer(0, io, nil, args, writes: true)
    def write(io, *args) = __transfer(1, io, nil, args, writes: false)
    def pread(io, from, *args) = __transfer(2, io, from, args, writes: true)
    def pwrite(io, from, *args) = __transfer(3, io, from, args, writes: false)

    def each(*args, &block)
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..3)" if args.size > 3
      type = args.empty? ? :U8 : args[0]
      type = type.to_sym if type.is_a?(String)
      return enum_for(:each, type, *args.drop(1)) unless block
      __assert_valid
      _, width = Arguments.type(type)
      offset = args.size > 1 ? Arguments.offset(args[1]) : 0
      count = args.size > 2 ? Arguments.length(args[2]) : [size - offset, 0].max / width
      count.times do |index|
        current = offset + (index * width)
        yield current, get_value(type, current)
      end
      self
    end

    def ~
      __assert_valid
      result = self.class.allocate
      return result if empty?
      result.__send__(:__allocate, size, Arguments.default_flags(size))
      __buffer(Operation::INVERT_INTO, result)
    end

    def not!
      __assert_writable
      __assert_valid
      __buffer(Operation::INVERT_INTO, self)
      self
    end

    def &(mask) = __masked(0, mask)
    def |(mask) = __masked(1, mask)
    def ^(mask) = __masked(2, mask)
    def and!(mask) = __mask_in_place(0, mask)
    def or!(mask) = __mask_in_place(1, mask)
    def xor!(mask) = __mask_in_place(2, mask)

    private :__buffer

    private

    def __flag?(flag) = __buffer(Operation::FLAGS) & flag != 0

    def __allocate(size, flags)
      raise AllocationError, 'Could not allocate buffer!' unless __buffer(Operation::ALLOCATE, size, flags)
    end

    def __assert_valid
      raise InvalidatedError, 'Buffer has been invalidated!' unless valid?
    end

    def __assert_writable
      raise AccessError, 'Buffer is not writable!' if readonly?
    end

    def __span(args)
      offset = args.empty? ? 0 : Arguments.offset(args[0])
      length = args.size > 1 ? Arguments.length(args[1]) : [size - offset, 0].max
      [offset, length]
    end

    def __buffer_argument(value)
      return value if value.is_a?(IO::Buffer)
      raise TypeError, "wrong argument type #{value.nil? ? 'nil' : value.class} (expected IO::Buffer)"
    end

    def __mask_argument(mask)
      mask = __buffer_argument(mask)
      mask.__send__(:__assert_valid)
      raise MaskError, 'Zero-length mask given!' if mask.empty?
      mask
    end

    def __masked(kind, mask)
      __assert_valid
      mask = __mask_argument(mask)
      result = self.class.allocate
      return result if empty?
      result.__send__(:__allocate, size, Arguments.default_flags(size))
      __buffer(Operation::MASK_INTO, kind, mask, result)
    end

    def __mask_in_place(kind, mask)
      __assert_writable
      __assert_valid
      mask = __mask_argument(mask)
      __buffer(Operation::MASK_INTO, kind, mask, self)
      self
    end

    def __transfer(kind, io, from, args, writes:)
      raise ArgumentError, "wrong number of arguments (given #{args.size + (from.nil? ? 1 : 2)})" if args.size > 2
      __assert_writable if writes
      __assert_valid
      offset = args.size > 1 ? Arguments.offset(args[1]) : 0
      length = args.empty? ? [size - offset, 0].max : Arguments.length(args[0])
      raise ArgumentError, 'Specified offset+length exceeds buffer size!' if offset + length > size
      fd = Arguments.file_descriptor(io)
      from = Arguments.integer(from) unless from.nil?
      __buffer(Operation::TRANSFER, kind, fd, offset, length, from)
    end
  end
end
