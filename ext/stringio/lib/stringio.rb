# frozen_string_literal: true

class StringIO
  VERSION = "3.2.0"

  include Enumerable

  # dup and reopen(other) share the buffer, cursor and lock. Closing a
  # stream only affects that handle. Keep the slots in sync with stringio.rs.
  BUFFER = 0
  POS = 1
  LINENO = 2
  LOCK = 3
  ENCODING = 4
  FLAGS = 5
  private_constant :BUFFER, :POS, :LINENO, :LOCK, :ENCODING, :FLAGS

  def self.open(*args, **kwargs)
    io = new(*args, **kwargs)
    return io unless block_given?

    begin
      yield io
    ensure
      io.close
      io.instance_variable_get(:@state)[BUFFER] = nil
    end
  end

  private def initialize(string = String.new(encoding: Encoding.default_external), mode = nil, **options)
    warn("warning: StringIO::new() does not take block; use StringIO::open() instead") if block_given?
    __open(string, mode, options)
  end

  private def __open(string, mode, options)
    flags, encoding, bom = rust_call!("nat_rust_stringio_options", mode, options)
    string = __string(string) unless string.nil?
    flags ||= string && string.frozen? ? IO::RDONLY : IO::RDWR
    access = flags & 3
    raise ArgumentError, "invalid access mode" if access == 3
    raise Errno::EACCES if string && string.frozen? && access != IO::RDONLY
    string.clear if string && (flags & IO::TRUNC) != 0
    if @state
      state = @state
      state[LOCK].synchronize do
        state[BUFFER] = string
        state[POS] = 0
        state[LINENO] = 0
        state[ENCODING] = encoding
        state[FLAGS] = flags
      end
    else
      @state = [string, 0, 0, Mutex.new, encoding, flags]
    end
    @read_closed = access == IO::WRONLY
    @write_closed = access == IO::RDONLY
    set_encoding_by_bom if bom
    self
  end

  def reopen(*args, **options)
    if args.size == 1 && !args.first.is_a?(String) && options.empty?
      source = args.first
      unless source.is_a?(StringIO)
        raise TypeError, "can't convert #{source.class} into StringIO" unless source.respond_to?(:to_strio)
        io = source.to_strio
        unless io.is_a?(StringIO)
          raise TypeError, "can't convert #{source.class} to StringIO (#{source.class}#to_strio gives #{io.class})"
        end
        source = io
      end
      @state = source.instance_variable_get(:@state)
      @read_closed = source.closed_read?
      @write_closed = source.closed_write?
      return self
    end
    raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..2)" if args.size > 2
    string = args.empty? ? String.new(encoding: Encoding.default_external) : args.first
    __open(string, args[1], options)
  end

  private def __check_state
    raise IOError, "uninitialized stream" unless @state
    raise FrozenError, "can't modify frozen #{self.class}" if frozen?
    @state
  end

  def string
    __check_state[BUFFER]
  end

  def lineno
    __check_state
    @state[LINENO]
  end

  def lineno=(line)
    __check_state
    @state[LINENO] = __integer(line)
  end

  def binmode
    set_encoding(Encoding::BINARY)
  end

  def close
    __check_state
    @read_closed = true
    @write_closed = true
    nil
  end

  def closed?
    closed_read? && closed_write?
  end

  def close_read
    __check_state
    raise IOError, "closing non-duplex IO for reading" if (@state[FLAGS] & 3) == IO::WRONLY
    @read_closed = true
    nil
  end

  def closed_read?
    __check_state
    @read_closed || (@state[FLAGS] & 3) == IO::WRONLY
  end

  def close_write
    __check_state
    raise IOError, "closing non-duplex IO for writing" if (@state[FLAGS] & 3) == IO::RDONLY
    @write_closed = true
    nil
  end

  def closed_write?
    __check_state
    @write_closed || (@state[FLAGS] & 3) == IO::RDONLY
  end

  def each(separator = $/, limit = nil, chomp: false)
    return enum_for(:each, separator, limit, chomp: chomp) unless block_given?
    __assert_not_read_closed

    separator, limit = __line_arguments(separator, limit)
    raise ArgumentError, "invalid limit: 0 for each_line" if limit == 0
    while (line = __next_line(separator, limit, chomp: chomp))
      yield line
    end

    self
  end
  alias each_line each

  def each_byte
    return enum_for(:each_byte) unless block_given?
    __assert_not_read_closed

    while (byte = getbyte)
      yield byte
    end

    self
  end

  def each_char
    return enum_for(:each_char) unless block_given?
    __assert_not_read_closed

    while (char = getc)
      yield char
    end

    self
  end

  def each_codepoint
    return enum_for(:each_codepoint) unless block_given?

    each_char { |c| yield c.ord }
  end

  def eof?
    __assert_not_read_closed
    pos >= size
  end
  alias eof eof?

  def external_encoding
    @state[ENCODING] || string&.encoding
  end

  def fcntl(*)
    raise NotImplementedError, "fcntl() function is unimplemented on this machine"
  end

  def fileno
    nil
  end

  def flush
    self
  end

  def fsync
    0
  end

  def getbyte
    __assert_not_read_closed
    state = @state
    state[LOCK].synchronize do
      byte = state[BUFFER]&.getbyte(state[POS])
      state[POS] += 1 if byte
      byte
    end
  end

  def getc
    __assert_not_read_closed
    state = @state
    state[LOCK].synchronize do
      bytes = state[BUFFER]&.byteslice(state[POS], 8)
      return if !bytes || bytes.empty?
      char = bytes.force_encoding(external_encoding)[0]
      state[POS] += char.bytesize
      char
    end
  end

  def gets(separator = $/, limit = nil, chomp: false)
    __assert_not_read_closed
    return $_ = nil if eof?

    separator, limit = __line_arguments(separator, limit)
    $_ = __next_line(separator, limit, chomp: chomp)
  end

  def internal_encoding
    nil
  end

  def isatty
    false
  end
  alias tty? isatty

  def pid
    nil
  end

  def pos
    __check_state
    @state[POS]
  end
  alias tell pos

  def pos=(new_index)
    __check_state
    new_index = __integer(new_index)
    raise Errno::EINVAL if new_index < 0

    @state[POS] = new_index
  end

  def print(*args)
    args = [$_] if args.empty?
    args.each { |arg| write(arg) }
    write($\) unless $\.nil?
    nil
  end

  def printf(format_str, *args)
    write(Kernel.sprintf(format_str, *args))
    nil
  end

  def puts(*args)
    args = [nil] if args.empty?
    args.each { |arg| puts_arg(arg, nil) }
    nil
  end

  private def puts_arg(arg, seen)
    ary =
      if arg.is_a?(Array)
        arg
      elsif !arg.is_a?(String) && arg.respond_to?(:to_ary)
        arg.to_ary
      end

    if ary
      seen ||= {}.compare_by_identity
      if seen.include?(ary)
        write("[...]\n")
        return
      end

      seen[ary] = true
      begin
        ary.each { |item| puts_arg(item, seen) }
      ensure
        seen.delete(ary)
      end
    else
      str = arg.is_a?(String) ? arg : arg.to_s
      str = Kernel.instance_method(:to_s).bind_call(arg) unless str.is_a?(String)
      write(str)
      write("\n") unless str.end_with?("\n")
    end
  end

  def read(length = nil, out_string = nil)
    __assert_not_read_closed
    return rust_call!("nat_rust_stringio_read_all", @state) if length.nil? && out_string.nil?

    return nil if length.nil? && !string
    out_string = __string(out_string) unless out_string.nil?
    length = __integer(length) unless length.nil?
    raise ArgumentError, "negative length #{length} given" if length && length < 0

    state = @state
    state[LOCK].synchronize do
      result = state[BUFFER]&.byteslice(state[POS], length || size)
      if result.nil? || result.empty?
        out_string&.clear
        return nil if length && length > 0
        return out_string || String.new(encoding: length ? Encoding::BINARY : external_encoding)
      end
      encoding = length ? (out_string&.encoding || Encoding::BINARY) : external_encoding
      result.force_encoding(encoding)
      out_string&.replace(result)
      state[POS] += result.bytesize
      out_string || result
    end
  end

  def pread(length, offset, out_string = nil)
    __assert_not_read_closed
    length = __integer(length)
    offset = __integer(offset)
    raise ArgumentError, "negative length #{length} given" if length < 0
    raise Errno::EINVAL if offset < 0
    out_string = __string(out_string) unless out_string.nil?
    bytes = string&.byteslice(offset, length)
    raise EOFError, "end of file reached" if length > 0 && (!bytes || bytes.empty?)
    bytes ||= "".b
    bytes.force_encoding(out_string&.encoding || Encoding::BINARY)
    out_string ? out_string.replace(bytes) : bytes
  end

  def read_nonblock(length = nil, buffer = nil, exception: true)
    result = read(length, buffer)
    if result.nil?
      raise EOFError, "end of file reached" if exception
      return nil
    end
    result
  end
  alias sysread read_nonblock

  def readbyte
    raise EOFError, "end of file reached" if eof?
    getbyte
  end

  def readchar
    raise EOFError, "end of file reached" if eof?
    getc
  end

  def readline(...)
    raise EOFError, "end of file reached" if eof?
    gets(...)
  end

  def readlines(separator = $/, limit = nil, chomp: false)
    __assert_not_read_closed

    separator, limit = __line_arguments(separator, limit)
    raise ArgumentError, "invalid limit: 0 for readlines" if limit == 0
    lines = []
    while (line = __next_line(separator, limit, chomp: chomp))
      lines << line
    end
    lines
  end

  def readpartial(length = nil, out_string = nil)
    result = read(length, out_string)
    raise EOFError, "end of file reached" if result.nil?
    result
  end

  def rewind
    __check_state
    rust_call!("nat_rust_stringio_rewind", @state)
  end

  def seek(offset, whence = IO::SEEK_SET)
    raise IOError, "closed stream" if closed?
    offset = __integer(offset)
    @state[LOCK].synchronize do
      case whence
      when IO::SEEK_CUR
        offset += pos
      when IO::SEEK_END
        offset += size
      when IO::SEEK_SET, nil
      else
        raise Errno::EINVAL, "invalid whence"
      end
      self.pos = offset
    end
    0
  end

  def set_encoding(external_encoding, _ = nil, **_options)
    __check_state
    external_encoding = Encoding.find(external_encoding) if external_encoding.is_a?(String)
    @state[ENCODING] = external_encoding || Encoding.default_external
    string.force_encoding(@state[ENCODING]) if string && !closed_write? && !string.frozen?
    self
  end

  def set_encoding_by_bom
    return nil if closed_read? || !string
    if @state[BUFFER].byteslice(0, 4) == "\x00\x00\xFE\xFF".b
      set_encoding(Encoding::UTF_32BE)
    elsif @state[BUFFER].byteslice(0, 4) == "\xFF\xFE\x00\x00".b
      set_encoding(Encoding::UTF_32LE)
    elsif @state[BUFFER].byteslice(0, 2) == "\xFE\xFF".b
      set_encoding(Encoding::UTF_16BE)
    elsif @state[BUFFER].byteslice(0, 2) == "\xFF\xFE".b
      set_encoding(Encoding::UTF_16LE)
    elsif @state[BUFFER].byteslice(0, "\u{FEFF}".bytesize) == "\u{FEFF}".b
      set_encoding(Encoding::UTF_8)
    else
      @state[POS] = 0
      return nil
    end
    @state[POS] = "\u{FEFF}".encode(external_encoding).bytesize
    external_encoding
  end

  def size
    string ? string.bytesize : 0
  end
  alias length size

  def string=(string)
    __check_state
    buffer = __string(string)
    state = @state
    state[LOCK].synchronize do
      state[BUFFER] = buffer
      state[FLAGS] = buffer.frozen? ? IO::RDONLY : IO::RDWR
      state[POS] = 0
      state[LINENO] = 0
    end
    buffer
  end

  def sync
    true
  end

  def sync=(arg)
    arg
  end

  def truncate(length)
    __assert_not_write_closed
    rust_call!("nat_rust_stringio_truncate", @state, length)
  end

  def ungetbyte(value)
    __assert_not_read_closed
    return if value.nil?
    bytes = value.is_a?(Integer) ? (value & 255).chr : __string(value)
    __unget(bytes)
  end

  def ungetc(value)
    __assert_not_read_closed
    return if value.nil?
    bytes = value.is_a?(Integer) ? value.chr(external_encoding) : __string(value)
    __unget(bytes)
  end

  private def __unget(bytes)
    return if bytes.empty? || !string
    state = @state
    state[LOCK].synchronize do
      buffer = state[BUFFER]
      cursor = state[POS]
      start = [cursor - bytes.bytesize, 0].max
      copy = buffer.b
      copy << "\0" * (start - copy.bytesize) if start > copy.bytesize
      copy[start, cursor - start] = bytes.b
      buffer.replace(copy.force_encoding(buffer.encoding))
      state[POS] = start
    end
    nil
  end

  def putc(argument)
    __assert_not_write_closed

    char = argument.is_a?(String) ? argument[0] : (__integer(argument) & 255).chr
    write(char)

    argument
  end

  def write(*args)
    __assert_not_write_closed
    written = rust_call!("nat_rust_stringio_append", @state, args)
    return written if written

    total = 0
    args.each do |arg|
      arg = arg.to_s unless arg.is_a?(String)
      __assert_not_write_closed
      next unless string
      encoding = external_encoding
      if encoding != Encoding::BINARY && encoding != Encoding::US_ASCII && encoding != arg.encoding &&
           arg.encoding != Encoding::BINARY
        arg = arg.encode(encoding)
      end
      count = arg.bytesize
      next if count == 0
      state = @state
      state[LOCK].synchronize do
        buffer = state[BUFFER]
        raise IOError, "not modifiable string" if buffer.frozen?
        size = buffer.bytesize
        offset = (state[FLAGS] & IO::APPEND) == 0 ? state[POS] : size
        if offset >= size
          if offset > size
            arg = arg.dup if arg.equal?(buffer)
            buffer.append_as_bytes("\0" * (offset - size))
          end
          buffer.append_as_bytes(arg)
        else
          copy = buffer.b
          copy[offset, count] = arg.b
          buffer.replace(copy.force_encoding(buffer.encoding))
        end
        state[POS] = offset + count
      end
      total += count
    end
    total
  end

  def syswrite(argument)
    write(argument)
  end

  def write_nonblock(argument, exception: true)
    write(argument)
  end

  def <<(argument)
    write(argument)
    self
  end

  private def __assert_not_read_closed
    raise IOError, "not opened for reading" if closed_read?
  end

  private def __assert_not_write_closed
    raise IOError, "not opened for writing" if closed_write?
  end

  private def __string(value)
    return value if value.is_a?(String)
    String.try_convert(value) || raise(TypeError, "no implicit conversion of #{value.class} into String")
  end

  private def __integer(value)
    return value if value.is_a?(Integer)
    raise TypeError, "no implicit conversion of #{value.class} into Integer" unless value.respond_to?(:to_int)
    result = value.to_int
    unless result.is_a?(Integer)
      raise TypeError, "can't convert #{value.class} into Integer (#{value.class}#to_int gives #{result.class})"
    end
    result
  end

  private def __line_arguments(separator, limit)
    if !separator.nil? && !separator.is_a?(String)
      string = String.try_convert(separator)
      if string
        separator = string
      elsif limit.nil?
        limit = __integer(separator)
        separator = $/
      else
        raise TypeError, "no implicit conversion of #{separator.class} into String"
      end
    end
    limit = __integer(limit) unless limit.nil?
    [separator, limit&.negative? ? nil : limit]
  end

  private def __next_line(separator, limit, chomp: false)
    __assert_not_read_closed
    return +"" if limit == 0

    state = @state
    state[LOCK].synchronize do
      buffer = state[BUFFER]
      start = state[POS]
      return if !buffer || start >= buffer.bytesize

      paragraph = separator == ""
      separator = nil if paragraph
      # Scan from the byte cursor. After a partial read the cursor can
      # fall inside a character, so treat that suffix as a new string.
      if limit || (start > 0 && !buffer.ascii_only?)
        remaining = buffer.byteslice(start, buffer.bytesize)
        offset = remaining.byteindex(separator) if separator
        length = offset ? offset + separator.bytesize : remaining.bytesize
        if limit && limit < length
          length = 0
          remaining.each_char do |char|
            length += char.bytesize
            break if length >= limit
          end
        end
        finish = start + length
      else
        offset = buffer.byteindex(separator, start) if separator
        finish = offset ? offset + separator.bytesize : buffer.bytesize
      end
      if paragraph
        start += 1 while start < finish && buffer.getbyte(start) == 10
        return if start == finish
        # Paragraphs include the entire run of blank lines. Match bytes
        # so a multibyte prefix doesn't shift the cursor.
        boundary = buffer.byteslice(start, finish - start).b.match(/\r?\n(?:\r?\n)+/)
        finish = start + boundary.end(0) if boundary
      end
      result = buffer.byteslice(start, finish - start).force_encoding(external_encoding)
      state[POS] = finish
      state[LINENO] += 1
      if chomp
        if paragraph
          result = result.byteslice(0, boundary.begin(0)) if boundary
        else
          result.chomp!(separator || "\n")
        end
      end
      result
    end
  end
end
