class File
  SEPARATOR = '/'.freeze
  Separator = SEPARATOR
  ALT_SEPARATOR = nil
  PATH_SEPARATOR = ':'.freeze
  BINARY = 0

  # NATFIXME: File.join still has many unhandled special cases
  def self.join(*parts)
    parts = parts.flatten
    # pre-validate parts
    parts =
      parts.map do |item|
        item = item.to_path if item.respond_to?(:to_path)
        item = item.to_str if item.respond_to?(:to_str)
        raise TypeError, "no implicit conversion of #{item.class} into String" unless item.is_a?(String)
        item
      end
    case parts.size
    when 0
      ''
    when 1
      parts[0].dup
    else
      parts.join(SEPARATOR).gsub(/#{SEPARATOR}{2,}/, SEPARATOR)
    end
  end

  def self.split(path)
    [dirname(path), basename(path)]
  end

  def self.basename(path, ext = nil)
    path = path.to_path if path.respond_to?(:to_path)
    path = path.to_str if path.respond_to?(:to_str)
    raise TypeError, 'path must be convertible to String' unless path.is_a?(String)
    unless path.encoding.ascii_compatible?
      raise Encoding::CompatibilityError, "path name must be ASCII-compatible (#{path.encoding})"
    end

    base =
      path.sub(/#{SEPARATOR}+\z/, '') # strip all trailing separators
        .split(SEPARATOR)[
        -1
      ]

    if base.nil? or base.empty?
      return SEPARATOR.dup if path.start_with?(SEPARATOR)
      return ''
    end

    # Optional file-extension removal, which accepts a file-glob like extension
    # which is converted into a regex
    if ext
      raise TypeError, 'ext must be a string' unless ext.is_a?(String)
      if ext == '.*'
        base = base.sub(/\.[^.]+\z/, '')
      elsif base.end_with?(ext)
        base = base[0..(-1 * (ext.size + 1))]
      end
    end
    base.dup
  end

  def self.dirname(path, depth = 1)
    path = path.to_path if path.respond_to?(:to_path)
    path = path.to_str if path.respond_to?(:to_str)
    raise TypeError, 'path must be convertible to String' unless path.is_a?(String)
    unless path.encoding.ascii_compatible?
      raise Encoding::CompatibilityError, "path name must be ASCII-compatible (#{path.encoding})"
    end
    depth = depth.to_int if !depth.is_a?(Integer) && depth.respond_to?(:to_int)
    if depth < 0
      raise ArgumentError, "negative level: #{depth}"
    elsif depth == 0
      return path
    end
    tokens =
      path.sub(/#{SEPARATOR}+\z/, '') # strip all trailing separators
        .split(SEPARATOR) # then split on separator
    depth.times do
      tokens.pop # remove file/dirs from the end
      # effectively remove any additional trailing separators.
      tokens.pop while tokens[-1] == ''
    end
    dir = tokens.join(SEPARATOR)
    return SEPARATOR if dir.empty? && path.start_with?(SEPARATOR)
    return '.' if dir.empty?
    dir
  end

  def self.extname(path)
    file = File.basename(path)
    return '' unless file.include?('.') # no ext if no period
    return '' if file =~ /^\.+\z/ # no ext if all periods
    return '' if file.start_with?('.') && !file[1..].include?('.')
    return '.' if file.end_with?('.') # ext is a period if ends with period
    file.sub(/^.*\./, '.')
  end

  # NOTE: This method is implemented with Regexps, and that was most certainly a mistake.
  # If you feel the need to fix a bug here, I'm sorry. We should really rewrite this
  # with a proper tokenizer and state machine.
  def self.fnmatch(pattern, path, flags = 0)
    raise TypeError, "no implicit conversion of #{pattern.class} into String" unless pattern.is_a?(String)

    path = path.to_path if !path.is_a?(String) && path.respond_to?(:to_path)
    raise TypeError, "no implicit conversion of #{path.class} into String" unless path.is_a?(String)

    flags = flags.to_int if !flags.is_a?(Integer) && flags.respond_to?(:to_int)
    raise TypeError, "no implicit conversion of #{flags.class} into Integer" unless flags.is_a?(Integer)

    if flags & FNM_CASEFOLD != 0
      pattern = pattern.upcase
      path = path.upcase
    end

    pattern = pattern.gsub(/\.|\(|\)|\||(?<!\[)\^|\$|!|\+/) { |m| '\\' + m }

    if flags & FNM_EXTGLOB != 0
      pattern =
        pattern.gsub(/\{([^}]*)\}/) do |m|
          # FIXME: $1 not set here
          "(#{m[1...-1].tr(',', '|')})"
        end
    end

    if flags & FNM_PATHNAME != 0
      return true if path == ".#{SEPARATOR}" && pattern.start_with?("\\.#{SEPARATOR}**")

      if flags & FNM_DOTMATCH == 0
        return false if path == '.' && pattern != '\.**' && pattern != '\.*'

        file = path.match(/(?<=#{SEPARATOR})[^#{SEPARATOR}]*\z/)&.to_s || path
        dir = path.slice(0, path.size - file.size)
        file_pattern = pattern.match(/(?<=#{SEPARATOR})[^#{SEPARATOR}]*\z/)&.to_s || pattern
        dir_pattern = pattern.slice(0, pattern.size - file_pattern.size)
        if dir =~ /^\.|#{SEPARATOR}\./ && dir_pattern !~ /^\\\.|#{SEPARATOR}\\\./
          # directory part of pattern does not allow hidden directories
          return false
        end
        if file =~ /^\.|#{SEPARATOR}\./ && file_pattern !~ /^\\\.|#{SEPARATOR}\\\./
          # file part of pattern does not allow hidden files
          return false
        end
      end

      pattern =
        pattern.gsub(/\*\*(#{SEPARATOR}.?)?|\*#{SEPARATOR}?/) do |m|
          case m
          when "**#{SEPARATOR}*", "*#{SEPARATOR}*"
            '.*'
          when /^\*\*#{SEPARATOR}(.)/
            "(.*#{SEPARATOR}|\\A)#{$1}"
          when "**#{SEPARATOR}"
            ".*#{SEPARATOR}"
          when '**', '*'
            "[^#{SEPARATOR}]*"
          when "*#{SEPARATOR}"
            "[^#{SEPARATOR}]*#{SEPARATOR}"
          else
            raise "invariant: #{m}"
          end
        end
      pattern = pattern.gsub(/\?/, "[^#{SEPARATOR}]").gsub(/\[((?!\^)[^\]]*)#{SEPARATOR}([^\]]*)\]/, '[\1\2]')
    else
      return false if flags & FNM_DOTMATCH == 0 && path.start_with?('.') && !pattern.start_with?('\.')
      pattern = pattern.gsub(/\*?\*/, '.*').gsub(/\?/, '.')
    end

    return false if pattern.include?('[]')

    pattern = pattern.gsub(/\[\\!/, '[^')

    Regexp.new('\A' + pattern + '\z').match?(path)
  end

  class << self
    alias fnmatch? fnmatch
  end
  def self.stat(path) = __stat_path(path, follow: true, quiet: false)
  def self.lstat(path) = __stat_path(path, follow: false, quiet: false)

  def self.size(path)
    io = __io_for(path)
    return __checked_stat(__stat(io.fileno, true, true), nil).size if io
    stat(path).size
  end

  def self.exist?(path) = !__stat_path(path).nil?
  def self.file?(path) = __stat_path(path)&.file? || false
  def self.directory?(path) = __object_stat(path)&.directory? || false
  def self.symlink?(path) = __stat_path(path, follow: false)&.symlink? || false
  def self.blockdev?(path) = __stat_path(path)&.blockdev? || false
  def self.chardev?(path) = __stat_path(path)&.chardev? || false
  def self.setuid?(path) = __stat_path(path)&.setuid? || false
  def self.setgid?(path) = __stat_path(path)&.setgid? || false
  def self.sticky?(path) = __stat_path(path)&.sticky? || false
  def self.owned?(path) = __stat_path(path)&.owned? || false
  def self.zero?(path) = __stat_path(path)&.zero? || false
  def self.empty?(path) = zero?(path)
  def self.size?(path) = __object_stat(path)&.size?
  def self.world_readable?(path) = __stat_path(path)&.world_readable?
  def self.world_writable?(path) = __stat_path(path)&.world_writable?
  def self.ftype(path) = lstat(path).ftype

  def self.pipe?(path)
    __string_argument(path)
    __stat_path(path)&.pipe? || false
  end

  def self.socket?(path)
    __string_argument(path)
    __stat_path(path)&.socket? || false
  end

  def self.grpowned?(path)
    stat = __stat_path(path)
    return false unless stat
    stat.gid == Process.egid || Process.groups.include?(stat.gid)
  end

  def self.identical?(path1, path2)
    stat1 = __stat_path(path1)
    stat2 = __stat_path(path2)
    !stat1.nil? && !stat2.nil? && stat1.dev == stat2.dev && stat1.ino == stat2.ino
  end

  def self.path(path) = __path(path)
  def self.absolute_path?(path) = __path(path).start_with?('/')
  def self.readable?(path) = __file(0, __path(path), 4, true)
  def self.readable_real?(path) = __file(0, __path(path), 4, false)
  def self.writable?(path) = __file(0, __path(path), 2, true)
  def self.writable_real?(path) = __file(0, __path(path), 2, false)
  def self.executable?(path) = __file(0, __path(path), 1, true)
  def self.executable_real?(path) = __file(0, __path(path), 1, false)

  def self.symlink(from, to)
    __checked(__file(1, __path(from), __path(to)))
    0
  end

  def self.rename(from, to)
    __checked(__file(2, __path(from), __path(to)))
    0
  end

  def self.link(from, to)
    __checked(__file(3, __path(from), __path(to)))
    0
  end

  def self.mkfifo(path, mode = 0o666)
    raise TypeError, "no implicit conversion of #{mode.class} into Integer" unless mode.is_a?(Integer)
    __checked(__file(4, __path(path), mode))
    0
  end

  def self.chmod(mode, *paths)
    mode = __int(mode)
    paths.each { |path| __checked(__file(5, __path(path), mode)) }
    paths.size
  end

  def self.chown(uid, gid, *paths)
    uid = __owner_id(uid)
    gid = __owner_id(gid)
    paths.each { |path| __checked(__file(7, __path(path), uid, gid)) }
    paths.size
  end

  def self.umask(*args)
    raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..1)" if args.size > 1
    return __file(9, __int(args.first)) unless args.empty?
    mask = __file(9, 0)
    __file(9, mask)
    mask
  end

  def self.readlink(path) = __checked(__file(10, __path(path)))

  def self.realpath(path, dir = nil)
    path = __path(path)
    path = "#{__path(dir)}/#{path}" unless dir.nil?
    __checked(__file(11, path))
  end

  def self.realdirpath(path, dir = nil) = realpath(path, dir)

  def self.truncate(path, length)
    __checked(__file(12, __path(path), __int(length)))
    0
  end

  def self.unlink(*paths)
    paths.each { |path| __checked(__file(14, __path(path))) }
    paths.size
  end

  def self.delete(*paths) = unlink(*paths)

  def self.utime(atime, mtime, *paths)
    times =
      [atime, mtime].flat_map do |time|
        time = Time.now if time.nil?
        time = Time.at(time) unless time.is_a?(Time)
        [time.to_i, time.usec]
      end
    paths.each { |path| __checked(__file(16, __path(path), *times, true)) }
    paths.size
  end

  def self.lutime(atime, mtime, *paths)
    now = Time.now
    times =
      [atime, mtime].flat_map do |time|
        case time
        when nil
          [now.to_i, now.usec]
        when Time
          [time.to_i, time.usec]
        when Integer
          [time, 0]
        when Float
          [time.to_i, ((time - time.to_i) * 1_000_000).to_i]
        else
          raise TypeError, "can't convert #{time.class} into time"
        end
      end
    paths.each { |path| __checked(__file(16, __path(path), *times, false)) }
    paths.size
  end

  def self.__checked(result)
    raise SystemCallError.exception(result) if result.is_a?(Integer)
    result
  end

  def self.__integer(value)
    return value if value.is_a?(Integer)
    return value.to_int if value.respond_to?(:to_int)
    raise TypeError, 'no implicit conversion from nil to integer' if value.nil?
    raise TypeError, "no implicit conversion of #{value.class} into Integer"
  end

  def self.__int(value)
    number = __integer(value)
    raise RangeError, "bignum too big to convert into 'long'" if number.bit_length > 63
    raise RangeError, "integer #{number} too small to convert to 'int'" if number < -(2**31)
    raise RangeError, "integer #{number} too big to convert to 'int'" if number > (2**31) - 1
    number
  end

  def self.__owner_id(value)
    return -1 if value.nil?
    id = __integer(value)
    raise RangeError, "integer #{id} too small to convert to 'unsigned int'" if id < -(2**31)
    raise RangeError, "integer #{id} too big to convert to 'unsigned int'" if id > (2**32) - 1
    id
  end

  def self.__path(path)
    path = path.to_path if !path.is_a?(String) && path.respond_to?(:to_path)
    if !path.is_a?(String) && path.respond_to?(:to_str)
      converted = path.to_str
      unless converted.is_a?(String)
        raise TypeError, "can't convert #{path.class} to String (#{path.class}#to_str gives #{converted.class})"
      end
      path = converted
    end
    __string_argument(path)
    path
  end

  def self.__string_argument(path)
    return if path.is_a?(String)
    raise TypeError, 'no implicit conversion from nil to string' if path.nil?
    raise TypeError, "no implicit conversion of #{path.class} into String"
  end

  def self.__checked_stat(result, path)
    return result unless result.is_a?(Integer)
    raise path ? SystemCallError.exception(path, result) : SystemCallError.exception(result)
  end

  def self.__stat_path(path, follow: true, quiet: true)
    path = __path(path)
    result = __stat(path, false, follow)
    return(result.is_a?(Integer) ? nil : result) if quiet
    __checked_stat(result, path)
  end

  def self.__io_for(path)
    return path if path.is_a?(IO)
    path.to_io if path.respond_to?(:to_io)
  end

  def self.__object_stat(path)
    io = __io_for(path)
    return __stat_path(path) unless io
    result = __stat(io.fileno, true, true)
    result.is_a?(Integer) ? nil : result
  end

  private_class_method :__file,
                       :__checked,
                       :__integer,
                       :__owner_id,
                       :__stat,
                       :__path,
                       :__string_argument,
                       :__checked_stat,
                       :__stat_path,
                       :__io_for,
                       :__object_stat

  def self.atime(path) = __stat_for(path).atime
  def self.ctime(path) = __stat_for(path).ctime
  def self.mtime(path) = __stat_for(path).mtime

  def self.__stat_for(path)
    path.is_a?(IO) ? path.stat : File.stat(path)
  end
  private_class_method :__stat_for

  def chmod(mode)
    File.__send__(:__checked, File.__send__(:__file, 6, fileno, File.__send__(:__int, mode)))
    0
  end

  def chown(uid, gid)
    uid = File.__send__(:__owner_id, uid)
    gid = File.__send__(:__owner_id, gid)
    File.__send__(:__checked, File.__send__(:__file, 8, fileno, uid, gid))
    0
  end

  def truncate(length)
    File.__send__(:__checked, File.__send__(:__file, 13, fileno, File.__send__(:__int, length)))
    0
  end

  def flock(operation)
    operation = File.__send__(:__integer, operation)
    while true
      result = File.__send__(:__file, 15, fileno, operation)
      return 0 if result.nil?
      return false if result == Errno::EWOULDBLOCK::Errno
      raise SystemCallError.exception(result) unless result == Errno::EINTR::Errno
    end
  end

  def lstat = File.lstat(path)

  def atime = __open_stat.atime
  def ctime = __open_stat.ctime
  def mtime = __open_stat.mtime
  def size = __open_stat.size

  private

  def __open_stat
    raise IOError, 'closed stream' if closed?
    stat
  end

  class Stat
    def mode = __field(0)
    def uid = __field(1)
    def gid = __field(2)
    def size = __field(3)
    def dev = __field(4)
    def dev_major = __field(5)
    def dev_minor = __field(6)
    def rdev = __field(7)
    def rdev_major = __field(8)
    def rdev_minor = __field(9)
    def ino = __field(10)
    def nlink = __field(11)
    def blksize = __field(12)
    def blocks = __field(13)
    def atime = Time.at(__field(14), __field(15), :nanosecond)
    def mtime = Time.at(__field(16), __field(17), :nanosecond)
    def ctime = Time.at(__field(18), __field(19), :nanosecond)

    def birthtime
      seconds = __field(20)
      raise NotImplementedError, 'birthtime() function is unimplemented' if seconds.nil?
      Time.at(seconds, __field(21), :nanosecond)
    end

    def ftype
      case mode & 0o170000
      when 0o100000
        'file'
      when 0o040000
        'directory'
      when 0o120000
        'link'
      when 0o010000
        'fifo'
      when 0o060000
        'blockSpecial'
      when 0o020000
        'characterSpecial'
      when 0o140000
        'socket'
      else
        'unknown'
      end
    end

    def blockdev? = mode & 0o170000 == 0o060000
    def chardev? = mode & 0o170000 == 0o020000
    def directory? = mode & 0o170000 == 0o040000
    def pipe? = mode & 0o170000 == 0o010000
    def file? = mode & 0o170000 == 0o100000
    def socket? = mode & 0o170000 == 0o140000
    def symlink? = mode & 0o170000 == 0o120000
    def setuid? = mode & 0o4000 != 0
    def setgid? = mode & 0o2000 != 0
    def sticky? = mode & 0o1000 != 0
    def owned? = uid == Process.euid
    def zero? = size.zero?
    def size? = size.zero? ? nil : size
    def world_readable? = mode & 0o004 != 0 ? mode & 0o777 : nil
    def world_writable? = mode & 0o002 != 0 ? mode & 0o777 : nil

    def <=>(other)
      mtime <=> other.mtime if other.is_a?(File::Stat)
    end
  end
end

module FileTest
  %i[
    blockdev?
    chardev?
    directory?
    empty?
    executable?
    executable_real?
    exist?
    file?
    grpowned?
    identical?
    owned?
    pipe?
    readable?
    readable_real?
    setgid?
    setuid?
    size
    size?
    socket?
    sticky?
    symlink?
    world_readable?
    world_writable?
    writable?
    writable_real?
    zero?
  ].each { |name| define_singleton_method(name) { |*args| File.public_send(name, *args) } }
end
