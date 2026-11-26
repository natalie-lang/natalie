require 'natalie/inline'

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

    LITTLE_ENDIAN = 4
    BIG_ENDIAN = 8
    NETWORK_ENDIAN = BIG_ENDIAN
    HOST_ENDIAN = __rust_call__('nat_rust_io_buffer_host_little_endian') ? LITTLE_ENDIAN : BIG_ENDIAN
    PAGE_SIZE = __rust_call__('nat_rust_io_buffer_page_size')
    default_size = ENV['RUBY_IO_BUFFER_DEFAULT_SIZE'].to_i
    DEFAULT_SIZE = default_size > 0 ? default_size : [64 * 1024, PAGE_SIZE].max
  end
end
