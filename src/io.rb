class IO
  class TimeoutError < IOError
  end

  class << self
    alias for_fd new

    def open(*args, **kwargs)
      obj = new(*args, **kwargs)
      return obj unless block_given?

      begin
        yield(obj)
      ensure
        begin
          stat = obj.stat
          obj.fsync unless stat.blockdev? || stat.chardev? || stat.pipe? || stat.socket? && !obj.tty?
          obj.close
        rescue IOError => e
          raise unless e.message == 'closed stream'
        end
      end
    end

    def foreach(path, *args, **opts)
      raise NotImplementedError, 'no support for pipe in IO.foreach' if path.to_s.start_with?('|')
      return enum_for(:foreach, path, *args, **opts) unless block_given?

      mode = opts.delete(:mode) || 'r'
      chomp = opts.delete(:chomp)
      File.open(path, mode, **opts) do |io|
        io.each_line(*args, **opts.merge(chomp: chomp)) do |line|
          $_ = line
          yield line
        end
      end
      $_ = nil
    end

    def readlines(path, *args, **opts, &block)
      raise NotImplementedError, 'no support for pipe in IO.readlines' if path.to_s.start_with?('|')
      mode = opts.delete(:mode) || 'r'
      chomp = opts.delete(:chomp)
      File.open(path, mode, **opts) { |io| io.each_line(*args, **opts.merge(chomp: chomp), &block).to_a }
    end
  end

  def fcntl(command, argument = nil)
    __check_open
    command = __int_argument(command)
    result =
      if argument.nil?
        __io(3, command, nil, 0)
      elsif argument.is_a?(String)
        __io(3, command, argument, 1)
      else
        __io(3, command, __int_argument(argument), 0)
      end
    __io_result(result)
  end

  def fsync
    __check_open
    __io_result(__io(4))
    0
  end

  def fdatasync
    __check_open
    __io_result(__io(5))
    0
  end

  def close_on_exec?
    __check_open
    __io_result(__io(6))
  end

  def isatty
    __check_open
    __io(9)
  end
  alias tty? isatty

  ADVICE = %i[normal random sequential willneed dontneed noreuse].freeze
  private_constant :ADVICE

  def advise(advice, offset = 0, length = 0)
    __check_open
    unless advice.is_a?(Symbol)
      raise TypeError, 'no implicit conversion from nil to symbol' if advice.nil?
      raise TypeError, "no implicit conversion of #{advice.class} into Symbol"
    end
    offset = Integer.try_convert(offset) || raise(TypeError, "no implicit conversion of #{offset.class} into Integer")
    length = Integer.try_convert(length) || raise(TypeError, "no implicit conversion of #{length.class} into Integer")
    raise RangeError, "bignum too big to convert into 'long'" if offset.bit_length > 63 || length.bit_length > 63
    index = ADVICE.index(advice)
    raise NotImplementedError, "Unsupported advice: #{advice.inspect}" if index.nil?
    __io_result(__io(10, index, offset, length))
    nil
  end

  def pid
    pid = __io(11)
    return nil if pid.nil?
    __check_open
    pid
  end

  def lineno
    __check_readable
    __io(13)
  end

  def lineno=(number)
    __check_readable
    __io(14, __int_argument(number))
    number
  end

  def autoclose?
    __check_open
    __io(15)
  end

  def binmode?
    __check_open
    __io(17)
  end

  def sync
    __check_open
    __io(18)
  end

  def sync=(value)
    __check_open
    __io(19, value)
    value
  end

  def inspect
    path = __io(2)
    closed = __io(0)
    details =
      if path
        closed ? "#{path} (closed)" : path
      elsif closed
        '(closed)'
      else
        "fd #{__io(1)}"
      end
    "#<#{self.class}:#{details}>"
  end

  private :__io

  private

  def __write_failed(errno)
    raise IOError, 'not opened for writing' if @write_closed || !__io(23)
    raise SystemCallError.exception(errno)
  end

  def __check_open
    raise IOError, 'closed stream' if __io(0)
  end

  def __check_readable
    __check_open
    raise IOError, 'not opened for reading' unless __io(12)
  end

  def __io_result(result)
    raise SystemCallError.exception(-result) if result.is_a?(Integer) && result.negative?
    result
  end

  def __int_argument(value)
    number = Integer.try_convert(value)
    if number.nil?
      raise TypeError, 'no implicit conversion from nil to integer' if value.nil?
      raise TypeError, "no implicit conversion of #{value.class} into Integer"
    end
    raise RangeError, "integer #{number} too small to convert to 'int'" if number < -(2**31)
    raise RangeError, "integer #{number} too big to convert to 'int'" if number > (2**31) - 1
    number
  end

  public

  def syswrite(object)
    __check_open
    result = __io(20, object)
    __write_failed(-result) if result.negative?
    __io(4) if __io(18)
    result
  end

  def write_nonblock(object, exception: true)
    __check_open
    result = __io(21, object)
    return result unless result.negative?
    errno = -result
    if errno == Errno::EAGAIN::Errno
      return :wait_writable if exception == false
      error = SystemCallError.exception(errno)
      error.extend(IO::WaitWritable)
      raise error
    end
    __write_failed(errno)
  end

  def pwrite(object, offset)
    __check_open
    raise IOError, 'not opened for writing' unless __io(23)
    offset = Integer.try_convert(offset) || raise(TypeError, "no implicit conversion of #{offset.class} into Integer")
    __io_result(__io(22, object, offset))
  end

  def <<(object)
    write(object)
    self
  end

  def print(*objects)
    if objects.empty?
      write($_)
    else
      separator = $,
      objects.each_with_index do |object, index|
        write(separator) if index > 0 && !separator.nil?
        write(object)
      end
    end
    write($\) unless $\.nil?
    nil
  end

  def putc(character)
    raise IOError, 'closed stream' if closed?
    if character.is_a?(String)
      write(character[0])
    else
      code = character.is_a?(Integer) ? character : Integer.try_convert(character)
      raise TypeError, "no implicit conversion of #{character.class} into Integer" if code.nil?
      write((code & 0xff).chr)
    end
    character
  end

  def puts(*objects)
    if objects.empty?
      write("\n")
    else
      objects.each { |object| __puts_object(object, nil) }
    end
    nil
  end

  private def __puts_object(object, seen)
    if object.is_a?(String)
      __puts_string(object)
    elsif object.is_a?(Array) || object.respond_to?(:to_ary)
      array = object.is_a?(Array) ? object : object.to_ary
      seen ||= []
      if seen.any? { |entry| entry.equal?(array) }
        __puts_string('[...]')
      else
        seen.push(array)
        array.each { |item| __puts_object(item, seen) }
        seen.pop
      end
    else
      string = object.to_s
      string = Kernel.instance_method(:to_s).bind_call(object) unless string.is_a?(String)
      __puts_string(string)
    end
  end

  private def __puts_string(string)
    write(string)
    write("\n") unless string.end_with?("\n")
  end

  def printf(format_string, *arguments)
    print(Kernel.sprintf(format_string, *arguments))
  end

  def readlines(...)
    each_line(...).to_a
  end

  def each(*args, **opts)
    return enum_for(:each_line, *args, **opts) unless block_given?

    if args.size == 2
      sep, limit = args
    elsif args.size == 1
      arg = args.first
      if arg.nil?
        sep = nil
      elsif arg.respond_to?(:to_int)
        limit = arg
        sep = $/
      elsif arg.respond_to?(:to_str)
        sep = arg
      else
        raise TypeError, "no implicit conversion of #{args[0].class} into Integer"
      end
    elsif args.empty?
      sep = $/
      limit = nil
    else
      raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..2)"
    end

    sep = sep.to_str if sep.respond_to?(:to_str)
    raise TypeError, "no implicit conversion of #{sep.class} into String" if sep && !sep.is_a?(String)

    limit = limit.to_int if limit.respond_to?(:to_int)
    raise TypeError, "no implicit conversion of #{limit.class} into Integer" if limit && !limit.is_a?(Integer)

    limit = nil if limit&.negative?
    raise ArgumentError, "invalid limit: 0 for #{__method__}" if limit&.zero?

    chomp = opts.delete(:chomp)

    if sep.nil? && limit.nil?
      yield read
      return
    end

    if sep == ''
      sep = "\n\n"
      skip_leading_newlines = true
    end

    buf = String.new('', encoding: Encoding.default_external)
    get_bytes =
      lambda do |size|
        buf << read(1024) while !eof? && buf.bytesize < size
        return nil if eof? && buf.empty?
        buf.byteslice(0, size).force_encoding(Encoding.default_external)
      end
    advance =
      lambda do |size|
        buf = buf.byteslice(size..)
        if skip_leading_newlines
          num_leading_newlines = buf.match(/^\n+/).to_s.size
          buf = buf.byteslice(num_leading_newlines..)
        end
      end

    $. = 0
    loop do
      line = get_bytes.(limit || 1024)
      break unless line
      tries = 0
      until line.valid_encoding? || tries >= 4
        tries += 1
        line = get_bytes.(limit + tries)
      end
      if sep && (sep_index = line.index(sep))
        line = line[...(sep_index + sep.size)]
      end
      advance.(line.bytesize)
      line.chomp! if sep && sep_index && chomp

      $. += 1
      self.lineno += 1
      yield line
    end

    self
  end

  alias each_line each

  # The following are used in IO.select

  module WaitReadable
  end
  module WaitWritable
  end

  class EAGAINWaitReadable < Errno::EAGAIN
    include IO::WaitReadable
  end

  class EAGAINWaitWritable < Errno::EAGAIN
    include IO::WaitWritable
  end

  class EWOULDBLOCKWaitReadable < Errno::EWOULDBLOCK
    include IO::WaitReadable
  end

  class EWOULDBLOCKWaitWritable < Errno::EWOULDBLOCK
    include IO::WaitWritable
  end

  class EINPROGRESSWaitReadable < Errno::EINPROGRESS
    include IO::WaitReadable
  end

  class EINPROGRESSWaitWritable < Errno::EINPROGRESS
    include IO::WaitWritable
  end
end
