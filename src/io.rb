class IO
  class TimeoutError < IOError
  end

  def flush
    raise IOError, 'closed stream' if closed?

    # Writes go directly to the file descriptor.
    self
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

  def self.binread(name, length = nil, offset = nil)
    raise NotImplementedError, 'no support for pipe in IO.binread' if name.is_a?(String) && name.start_with?('|')
    file = File.new(name)
    begin
      file.pos = offset unless offset.nil?
      file.set_encoding(Encoding::BINARY)
      file.read(length)
    ensure
      file.close
    end
  end

  def self.read(name, length = nil, offset = nil, **options)
    external, internal, readable, bom = rust_call!('nat_rust_io_read_options', options)
    raise IOError, 'not opened for reading' unless readable
    raise NotImplementedError, 'no support for pipe in IO.read' if name.is_a?(String) && name.start_with?('|')
    file = File.new(name)
    begin
      file.set_encoding(external, internal)
      rust_call!('nat_rust_io_apply_file_bom', file, internal) if bom
      unless offset.nil?
        raise ArgumentError, "negative offset #{offset.inspect} given" if offset.is_a?(Integer) && offset.negative?
        file.pos = offset
      end
      file.read(length)
    ensure
      file.close
    end
  end

  def self.write(name, string, offset = nil, **options)
    mode = File::WRONLY | File::CREAT
    mode |= File::TRUNC if offset.nil?
    mode = options.delete(:mode) if options.key?(:mode)
    perm = options.delete(:perm)
    raise NotImplementedError, 'no support for pipe in IO.write' if name.is_a?(String) && name.start_with?('|')
    file =
      if options.key?(:open_args)
        arguments = options[:open_args].to_ary.dup
        keywords = arguments.last.is_a?(Hash) ? arguments.pop : {}
        File.new(name, *arguments, **keywords)
      else
        arguments = [name, mode]
        arguments << perm unless perm.nil?
        File.new(*arguments, **options)
      end
    begin
      file.pos = offset unless offset.nil?
      file.write(string)
    ensure
      file.close
    end
  end

  def self.binwrite(*arguments, **options) = write(*arguments, **options, binmode: true)

  def self.sysopen(path, mode = nil, perm = nil) = rust_call!('nat_rust_io_sysopen', path, mode, perm)

  def self.copy_stream(source, destination, length = nil, offset = nil)
    data = +''
    # Wrappers such as GzipReader expose the underlying stream through
    # to_io, but reads have to go through the wrapper.
    if !source.respond_to?(:read) && !source.respond_to?(:readpartial) && source.respond_to?(:to_io)
      source = source.to_io
    end
    if source.is_a?(IO)
      offset.nil? ? source.read(length, data) : source.pread(length, offset, data)
    elsif source.respond_to?(:read)
      source.read(length, data)
    elsif source.respond_to?(:readpartial)
      source.readpartial(length, data)
    else
      data = IO.read(source, length, offset)
    end

    if destination.is_a?(IO) || destination.respond_to?(:to_io)
      destination.to_io.write(data)
    elsif destination.respond_to?(:write)
      destination.write(data)
    else
      IO.write(destination, data)
    end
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

    buf = ''.b
    binary_separator = sep&.b
    get_bytes =
      lambda do |size|
        if size
          buf << read(1024) while buf.bytesize < size && !eof?
        else
          offset = 0
          loop do
            if (index = buf.index(binary_separator, offset))
              size = index + binary_separator.bytesize
              break
            end
            break if eof?
            # A delimiter can start at the end of one read and finish in the next.
            offset = [buf.bytesize - binary_separator.bytesize + 1, 0].max
            buf << read(1024)
          end
        end
        return nil if buf.empty? && eof?
        buf.byteslice(0, size || buf.bytesize).force_encoding(Encoding.default_external)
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
      line = get_bytes.(limit)
      break unless line
      tries = 0
      while limit && !line.valid_encoding? && tries < 4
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

  if Errno::EAGAIN.equal?(Errno::EWOULDBLOCK)
    EWOULDBLOCKWaitReadable = EAGAINWaitReadable
    EWOULDBLOCKWaitWritable = EAGAINWaitWritable
  else
    class EWOULDBLOCKWaitReadable < Errno::EWOULDBLOCK
      include IO::WaitReadable
    end

    class EWOULDBLOCKWaitWritable < Errno::EWOULDBLOCK
      include IO::WaitWritable
    end
  end

  class EINPROGRESSWaitReadable < Errno::EINPROGRESS
    include IO::WaitReadable
  end

  class EINPROGRESSWaitWritable < Errno::EINPROGRESS
    include IO::WaitWritable
  end
end
