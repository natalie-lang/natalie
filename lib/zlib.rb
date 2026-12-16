require 'zlib.rs'

c_include! '"zlib/zlib.h"'

ld_flags! '-lz'

module Zlib
  c_constant! 'ASCII', 'int', 'Z_ASCII'
  c_constant! 'BEST_COMPRESSION', 'int', 'Z_BEST_COMPRESSION'
  c_constant! 'BEST_SPEED', 'int', 'Z_BEST_SPEED'
  c_constant! 'BINARY', 'int', 'Z_BINARY'
  c_constant! 'DEFAULT_COMPRESSION', 'int', 'Z_DEFAULT_COMPRESSION'
  c_constant! 'DEFAULT_STRATEGY', 'int', 'Z_DEFAULT_STRATEGY'
  DEF_MEM_LEVEL = 8 # Not defined in the zlib source, value copied from MRI documentation
  c_constant! 'FILTERED', 'int', 'Z_FILTERED'
  c_constant! 'FINISH', 'int', 'Z_FINISH'
  c_constant! 'FIXED', 'int', 'Z_FIXED'
  c_constant! 'HUFFMAN_ONLY', 'int', 'Z_HUFFMAN_ONLY'
  c_constant! 'MAX_MEM_LEVEL', 'int', 'MAX_MEM_LEVEL'
  c_constant! 'MAX_WBITS', 'int', 'MAX_WBITS'
  c_constant! 'NO_COMPRESSION', 'int', 'Z_NO_COMPRESSION'
  c_constant! 'RLE', 'int', 'Z_RLE'
  c_constant! 'UNKNOWN', 'int', 'Z_UNKNOWN'

  class Error < StandardError
  end
  class BufError < Error
  end
  class DataError < Error
  end
  class MemError < Error
  end
  class NeedDict < Error
  end
  class StreamEnd < Error
  end
  class StreamError < Error
  end
  class VersionError < Error
  end

  def self._error(num)
    case num
    when 1
      raise StreamEnd
    when 2
      raise NeedDict
    when String
      raise Error, num
    when -2
      raise StreamError
    when -3
      raise DataError
    when -4
      raise MemError
    when -5
      raise BufError
    when -6
      raise VersionError
    else
      raise Error, 'unknown error'
    end
  end

  def self.adler32(string = nil, checksum = nil)
    rust_call!('nat_zlib_adler32', string, checksum)
  end

  def self.crc32(string = nil, crc = nil)
    raise TypeError, "wrong argument type #{string.class} (expected String)" unless string.nil? || string.is_a?(String)
    rust_call!('nat_zlib_crc32', string, crc)
  end

  def self.crc_table
    rust_call!('nat_zlib_crc_table')
  end

  def self.zlib_version
    rust_call!('nat_zlib_version')
  end

  def self.deflate(...)
    Deflate.deflate(...)
  end

  def self.inflate(...)
    Inflate.inflate(...)
  end

  def self.gunzip(input)
    # windowBits can also be greater than 15 for optional gzip encoding. Add
    # 16 to windowBits to write a simple gzip header and trailer around the
    # compressed data instead of a zlib wrapper.
    zstream = Zlib::Inflate.new(MAX_WBITS | 16)
    zstream << input
    zstream.finish.tap { zstream.close }
  end

  def self.gzip(src, level: nil, strategy: nil)
    # windowBits can also be greater than 15 for optional gzip encoding. Add
    # 16 to windowBits to write a simple gzip header and trailer around the
    # compressed data instead of a zlib wrapper.
    zstream =
      Zlib::Deflate.new(level || DEFAULT_COMPRESSION, MAX_WBITS | 16, DEF_MEM_LEVEL, strategy || DEFAULT_STRATEGY)
    zstream << src
    zstream.finish.tap { zstream.close }
  end

  class ZStream
    rust_call!('nat_zlib_native_class')

    def adler = rust_call!('nat_zlib_stream_field', 0)
    def avail_in = rust_call!('nat_zlib_stream_field', 1)
    def avail_out = rust_call!('nat_zlib_stream_field', 2)
    def data_type = rust_call!('nat_zlib_stream_field', 3)

    def closed? = rust_call!('nat_zlib_closed')

    def finish(&block) = _yield_output(rust_call!('nat_zlib_output'), &block)

    def close
      rust_call!('nat_zlib_close')
    end

    private

    # With a block, output goes to the block instead of being returned.
    def _yield_output(output)
      return output unless block_given?

      yield output unless output.empty?
      nil
    end
  end

  class Deflate < ZStream
    def initialize(
      level = DEFAULT_COMPRESSION,
      window_bits = MAX_WBITS,
      mem_level = DEF_MEM_LEVEL,
      strategy = DEFAULT_STRATEGY
    )
      rust_call!('nat_zlib_deflate_initialize', level, window_bits, mem_level, strategy)
    end

    def <<(string)
      rust_call!('nat_zlib_deflate', string, nil, false)
      self
    end

    def deflate(string, flush = nil, &block)
      _yield_output(rust_call!('nat_zlib_deflate', string, flush, true), &block)
    end

    def finish(&block) = _yield_output(rust_call!('nat_zlib_deflate_finish'), &block)

    def set_dictionary(dictionary)
      rust_call!('nat_zlib_deflate_set_dictionary', dictionary)
      dictionary
    end

    # zlib can't change the parameters of a stream that has output, so this
    # finishes the stream, resets it with the new parameters, and compresses
    # the original input again.
    def params(level, strategy)
      finish
      original = Zlib.inflate(rust_call!('nat_zlib_output', true))
      rust_call!('nat_zlib_deflate_reset_params', level, strategy)
      self << original
      nil
    end

    class << self
      def deflate(input, level = -1, &block)
        zstream = Zlib::Deflate.new(level)
        zstream << input
        zstream.finish(&block).tap { zstream.close }
      end

      def _error(num)
        Zlib._error(num)
      end
    end
  end

  class Inflate < ZStream
    def initialize(window_bits = MAX_WBITS)
      rust_call!('nat_zlib_inflate_initialize', window_bits)
    end

    def <<(string)
      rust_call!('nat_zlib_inflate', string, true)
      self
    end

    def inflate(string, _flush = nil, &block)
      _yield_output(rust_call!('nat_zlib_inflate', string, false), &block)
    end

    class << self
      def inflate(input, &block)
        zstream = Zlib::Inflate.new
        zstream << input
        zstream.finish(&block).tap { zstream.close }
      end

      def _error(num)
        Zlib._error(num)
      end
    end
  end

  class GzipFile
    class Error < Zlib::Error
    end

    attr_writer :comment, :orig_name

    def initialize(io)
      @io = io
      @closed = false
    end

    def close
      @closed = true
    end

    def closed?
      @closed
    end

    def comment
      raise GzipFile::Error, 'closed gzip stream' if @closed

      @comment
    end

    def orig_name
      raise GzipFile::Error, 'closed gzip stream' if @closed

      @orig_name
    end
  end

  class GzipWriter < GzipFile
    class << self
      def wrap(io)
        gzip_writer = new(io)
        yield(gzip_writer)
      ensure
        gzip_writer.close
      end
    end
  end
end
