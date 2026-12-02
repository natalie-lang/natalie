require 'natalie/inline'

class Dir
  class << self
    def open(path, encoding: nil)
      dir = new(path, encoding:)
      return dir unless block_given?
      begin
        yield dir
      ensure
        dir.close
      end
    end

    def children(path, encoding: nil) = open(path, encoding:, &:children)
    def entries(path, encoding: nil) = open(path, encoding:, &:entries)

    def each_child(path, encoding: nil, &block)
      return new(path, encoding:).each_child unless block
      open(path, encoding:) { |dir| dir.each_child(&block) }
      nil
    end

    def foreach(path, encoding: nil, &block)
      return new(path, encoding:).each unless block
      open(path, encoding:) { |dir| dir.each(&block) }
      nil
    end

    def chdir(path = (no_path = true))
      if no_path
        path = ENV['HOME'] || ENV['LOGDIR'] || raise(ArgumentError, 'HOME/LOGDIR not set')
      else
        path = __rust_call__('nat_rust_dir_path_argument', path)
      end
      previous = pwd
      __rust_call__('nat_rust_dir_chdir', path)
      return 0 unless block_given?
      begin
        yield path
      ensure
        __rust_call__('nat_rust_dir_chdir', previous)
      end
    end

    def chroot(path) = __rust_call__('nat_rust_dir_chroot', path)
    def mkdir(path, mode = 0o777) = __rust_call__('nat_rust_dir_mkdir', path, mode)
    def rmdir(path) = __rust_call__('nat_rust_dir_rmdir', path)
    alias delete rmdir
    alias unlink rmdir
    def pwd = __rust_call__('nat_rust_dir_pwd')
    alias getwd pwd
    def exist?(path) = File.directory?(path)

    def home(user = nil)
      return __rust_call__('nat_rust_dir_home') if user.nil?
      raise TypeError, "no implicit conversion of #{user.class} into String" unless user.is_a?(String)
      __rust_call__('nat_rust_dir_home', user) || raise(ArgumentError, "user #{user} doesn't exist")
    end

    def empty?(path)
      raise TypeError, "no implicit conversion of #{path.class} into String" unless path.is_a?(String)
      raise ArgumentError, 'path name contains null byte' if path.include?("\0")
      return false unless File.lstat(path).directory?
      children(path).empty?
    end

    # FIXME: we accept multiple patterns, but really this breaks if the patterns aren't very similar
    # e.g. combining "/foo/**/*.rb" with "./*.rb" is going to break.
    # We should run through the recurse process for each pattern I think.
    def glob(patterns, flags = 0, base: nil, sort: true)
      raise ArgumentError, "expected true or false as sort: #{sort.inspect}" if sort != true && sort != false

      unless block_given?
        result = to_enum(:glob, patterns, flags, base: base).to_a
        return sort ? result.sort : result
      end

      patterns =
        Array(patterns).map do |pattern|
          if pattern.is_a?(String)
            pattern
          elsif pattern.respond_to?(:to_path)
            pattern.to_path
          end
        end

      is_absolute = patterns.first.start_with?(File::SEPARATOR)
      flags |= File::FNM_PATHNAME | File::FNM_EXTGLOB
      base_given = !(base.nil? || base == '')

      unless base_given
        if is_absolute
          longest_real_path = patterns.first.split(File::SEPARATOR).take_while { |part| part !~ /\*|\?|\[|\{/ }
          base = longest_real_path.join(File::SEPARATOR)
          base = File.split(base).first unless File.directory?(base)
        else
          base = Dir.pwd unless base_given
        end
      end
      return unless File.directory?(base)

      raise ArgumentError, 'nul-separated glob pattern' if patterns.any? { |pat| pat.include?("\0") }

      follow_symlinks = patterns.grep(/(\A|[^*])\*#{File::SEPARATOR}/).any?
      start_with_dot = patterns.grep(/\A\./).any?
      dot_slash = patterns.grep(/\A\.#{File::SEPARATOR}/).any?
      end_with_slash = patterns.first.end_with?(File::SEPARATOR)

      recurse =
        lambda do |dir|
          dir_to_match = dir
          if is_absolute
            dir_to_match = File.join(base, dir)
          elsif end_with_slash && !dir.end_with?('/')
            if dir == '.' && !start_with_dot
              dir_to_match = '/' if base_given
            else
              dir_to_match = dir + '/'
            end
          end

          return if File.symlink?(dir) && !follow_symlinks

          yield dir_to_match if patterns.any? { |pattern| File.fnmatch(pattern, dir_to_match, flags) }

          Dir
            .children(File.join(base, dir))
            &.each do |path|
              relative_path = File.join(dir, path)
              relative_path.sub!(%r{^\./}, '') unless dot_slash
              path_to_match = is_absolute ? File.join(base, relative_path) : relative_path
              if File.directory?(File.join(base, relative_path))
                recurse.(relative_path)
              elsif patterns.any? { |pattern| File.fnmatch(pattern, path_to_match, flags) }
                yield path_to_match
              end
            end
        rescue Errno::EACCES
          :noop
        end

      recurse.('.')

      nil
    end

    alias [] glob
  end

  def initialize(path, encoding: nil)
    encoding = encoding.nil? ? Encoding.find('filesystem') : Encoding.find(encoding)
    __rust_call__('nat_rust_dir_open', path, encoding)
  end

  def read = __rust_call__('nat_rust_dir_read')
  def tell = __rust_call__('nat_rust_dir_tell')
  alias pos tell
  def rewind = __rust_call__('nat_rust_dir_rewind')

  def seek(position)
    __rust_call__('nat_rust_dir_seek', position)
    self
  end

  def pos=(position)
    __rust_call__('nat_rust_dir_seek', position)
  end

  def close = __rust_call__('nat_rust_dir_close')
  def fileno = __rust_call__('nat_rust_dir_fileno')
  def path = __rust_call__('nat_rust_dir_get_path')
  alias to_path path

  def inspect = "#<#{self.class}:#{path}>"

  def chdir(&)
    p = path
    Dir.chdir(p, &) if p
  end

  def each
    return enum_for(:each) { nil } unless block_given?
    while (name = read)
      yield name
    end
    self
  end

  def each_child
    return enum_for(:each_child) { nil } unless block_given?
    each { |name| yield name unless name == '.' || name == '..' }
  end

  def entries = each.to_a
  def children = each_child.to_a
end
