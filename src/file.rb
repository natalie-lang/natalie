require 'natalie/inline'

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
    path = self.path(path)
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
  def self.stat(path) = __rust_call__('nat_rust_file_stat', path)
  def self.lstat(path) = __rust_call__('nat_rust_file_lstat', path)
  def self.size(path) = __rust_call__('nat_rust_file_object_stat', path).size
  def self.exist?(path) = !__rust_call__('nat_rust_file_stat_quiet', path).nil?
  def self.file?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.file? || false
  def self.directory?(path) = __rust_call__('nat_rust_file_object_stat_quiet', path)&.directory? || false
  def self.symlink?(path) = __rust_call__('nat_rust_file_lstat_quiet', path)&.symlink? || false
  def self.blockdev?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.blockdev? || false
  def self.chardev?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.chardev? || false
  def self.setuid?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.setuid? || false
  def self.setgid?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.setgid? || false
  def self.sticky?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.sticky? || false
  def self.owned?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.owned? || false
  def self.zero?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.zero? || false
  def self.empty?(path) = zero?(path)
  def self.size?(path) = __rust_call__('nat_rust_file_object_stat_quiet', path)&.size?
  def self.world_readable?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.world_readable?
  def self.world_writable?(path) = __rust_call__('nat_rust_file_stat_quiet', path)&.world_writable?
  def self.pipe?(path) = __rust_call__('nat_rust_file_string_stat_quiet', path)&.pipe? || false
  def self.socket?(path) = __rust_call__('nat_rust_file_string_stat_quiet', path)&.socket? || false
  def self.ftype(path) = lstat(path).ftype

  def self.grpowned?(path)
    stat = __rust_call__('nat_rust_file_stat_quiet', path)
    return false unless stat
    stat.gid == Process.egid || Process.groups.include?(stat.gid)
  end

  def self.identical?(path1, path2)
    stat1 = __rust_call__('nat_rust_file_stat_quiet', path1)
    stat2 = __rust_call__('nat_rust_file_stat_quiet', path2)
    !stat1.nil? && !stat2.nil? && stat1.dev == stat2.dev && stat1.ino == stat2.ino
  end

  def self.path(path)
    path = __rust_call__('nat_rust_file_path', path)
    unless path.encoding.ascii_compatible?
      raise Encoding::CompatibilityError, "path name must be ASCII-compatible (#{path.encoding})"
    end
    path
  end
  def self.absolute_path?(path) = __rust_call__('nat_rust_file_path', path).start_with?('/')
  def self.readable?(path) = __rust_call__('nat_rust_file_access', path, 4, true)
  def self.readable_real?(path) = __rust_call__('nat_rust_file_access', path, 4, false)
  def self.writable?(path) = __rust_call__('nat_rust_file_access', path, 2, true)
  def self.writable_real?(path) = __rust_call__('nat_rust_file_access', path, 2, false)
  def self.executable?(path) = __rust_call__('nat_rust_file_access', path, 1, true)
  def self.executable_real?(path) = __rust_call__('nat_rust_file_access', path, 1, false)
  def self.symlink(from, to) = __rust_call__('nat_rust_file_symlink', from, to)
  def self.rename(from, to) = __rust_call__('nat_rust_file_rename', from, to)
  def self.link(from, to) = __rust_call__('nat_rust_file_link', from, to)
  def self.mkfifo(path, mode = 0o666) = __rust_call__('nat_rust_file_mkfifo', path, mode)
  def self.readlink(path) = __rust_call__('nat_rust_file_readlink', path)
  def self.realpath(path, dir = nil) = __rust_call__('nat_rust_file_realpath', path, dir)
  def self.realdirpath(path, dir = nil) = __rust_call__('nat_rust_file_realpath', path, dir)
  def self.truncate(path, length) = __rust_call__('nat_rust_file_truncate', path, length)

  def self.chmod(mode, *paths)
    mode = __rust_call__('nat_rust_file_int', mode)
    paths.each { |path| __rust_call__('nat_rust_file_chmod', path, mode) }
    paths.size
  end

  def self.chown(uid, gid, *paths)
    uid = __rust_call__('nat_rust_file_owner_id', uid)
    gid = __rust_call__('nat_rust_file_owner_id', gid)
    paths.each { |path| __rust_call__('nat_rust_file_chown', path, uid, gid) }
    paths.size
  end

  def self.umask(*args)
    raise ArgumentError, "wrong number of arguments (given #{args.size}, expected 0..1)" if args.size > 1
    __rust_call__('nat_rust_file_umask', args.first)
  end

  def self.unlink(*paths)
    paths.each { |path| __rust_call__('nat_rust_file_unlink', path) }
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
    paths.each { |path| __rust_call__('nat_rust_file_utime', path, times[0], times[1], times[2], times[3], true) }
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
    paths.each { |path| __rust_call__('nat_rust_file_utime', path, times[0], times[1], times[2], times[3], false) }
    paths.size
  end

  def self.atime(path) = __rust_call__('nat_rust_file_object_stat', path).atime
  def self.ctime(path) = __rust_call__('nat_rust_file_object_stat', path).ctime
  def self.mtime(path) = __rust_call__('nat_rust_file_object_stat', path).mtime

  def chmod(mode) = __rust_call__('nat_rust_file_fchmod', mode)
  def chown(uid, gid) = __rust_call__('nat_rust_file_fchown', uid, gid)
  def truncate(length) = __rust_call__('nat_rust_file_ftruncate', length)
  def flock(operation) = __rust_call__('nat_rust_file_flock', operation)
  def lstat = File.lstat(path)
  def atime = __rust_call__('nat_rust_file_open_stat').atime
  def ctime = __rust_call__('nat_rust_file_open_stat').ctime
  def mtime = __rust_call__('nat_rust_file_open_stat').mtime
  def size = __rust_call__('nat_rust_file_open_stat').size

  class Stat
    def mode = __rust_call__('nat_rust_file_stat_field', 0)
    def uid = __rust_call__('nat_rust_file_stat_field', 1)
    def gid = __rust_call__('nat_rust_file_stat_field', 2)
    def size = __rust_call__('nat_rust_file_stat_field', 3)
    def dev = __rust_call__('nat_rust_file_stat_field', 4)
    def dev_major = __rust_call__('nat_rust_file_stat_field', 5)
    def dev_minor = __rust_call__('nat_rust_file_stat_field', 6)
    def rdev = __rust_call__('nat_rust_file_stat_field', 7)
    def rdev_major = __rust_call__('nat_rust_file_stat_field', 8)
    def rdev_minor = __rust_call__('nat_rust_file_stat_field', 9)
    def ino = __rust_call__('nat_rust_file_stat_field', 10)
    def nlink = __rust_call__('nat_rust_file_stat_field', 11)
    def blksize = __rust_call__('nat_rust_file_stat_field', 12)
    def blocks = __rust_call__('nat_rust_file_stat_field', 13)
    def atime =
      Time.at(__rust_call__('nat_rust_file_stat_field', 14), __rust_call__('nat_rust_file_stat_field', 15), :nanosecond)
    def mtime =
      Time.at(__rust_call__('nat_rust_file_stat_field', 16), __rust_call__('nat_rust_file_stat_field', 17), :nanosecond)
    def ctime =
      Time.at(__rust_call__('nat_rust_file_stat_field', 18), __rust_call__('nat_rust_file_stat_field', 19), :nanosecond)

    def birthtime
      seconds = __rust_call__('nat_rust_file_stat_field', 20)
      raise NotImplementedError, 'birthtime() function is unimplemented' if seconds.nil?
      Time.at(seconds, __rust_call__('nat_rust_file_stat_field', 21), :nanosecond)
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
