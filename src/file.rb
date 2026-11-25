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
  def self.atime(path) = __stat_for(path).atime
  def self.ctime(path) = __stat_for(path).ctime
  def self.mtime(path) = __stat_for(path).mtime

  def self.__stat_for(path)
    path.is_a?(IO) ? path.stat : File.stat(path)
  end
  private_class_method :__stat_for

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
