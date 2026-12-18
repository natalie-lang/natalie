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
        path = rust_call!('nat_rust_dir_path_argument', path)
      end
      previous = pwd
      rust_call!('nat_rust_dir_chdir', path)
      return 0 unless block_given?
      begin
        yield path
      ensure
        rust_call!('nat_rust_dir_chdir', previous)
      end
    end

    def chroot(path) = rust_call!('nat_rust_dir_chroot', path)
    def mkdir(path, mode = 0o777) = rust_call!('nat_rust_dir_mkdir', path, mode)
    def rmdir(path) = rust_call!('nat_rust_dir_rmdir', path)
    alias delete rmdir
    alias unlink rmdir
    def pwd = rust_call!('nat_rust_dir_pwd')
    alias getwd pwd
    def exist?(path) = File.directory?(path)

    def home(user = nil)
      return rust_call!('nat_rust_dir_home') if user.nil?
      raise TypeError, "no implicit conversion of #{user.class} into String" unless user.is_a?(String)
      rust_call!('nat_rust_dir_home', user) || raise(ArgumentError, "user #{user} doesn't exist")
    end

    def empty?(path)
      raise TypeError, "no implicit conversion of #{path.class} into String" unless path.is_a?(String)
      raise ArgumentError, 'path name contains null byte' if path.include?("\0")
      return false unless File.lstat(path).directory?
      children(path).empty?
    end

    def glob(patterns, flags = 0, base: nil, sort: true)
      raise ArgumentError, "expected true or false as sort: #{sort.inspect}" if sort != true && sort != false

      return to_enum(:glob, patterns, flags, base:, sort:).to_a unless block_given?

      patterns =
        Array(patterns).map do |pattern|
          if pattern.is_a?(String)
            pattern
          elsif pattern.respond_to?(:to_path)
            pattern.to_path
          end
        end

      flags |= File::FNM_PATHNAME | File::FNM_EXTGLOB
      raise ArgumentError, 'nul-separated glob pattern' if patterns.any? { |pat| pat.include?("\0") }

      patterns.each do |pattern|
        if sort
          matches = []
          glob_pattern(pattern, flags, base) { |path| matches << path }
          matches.sort.each { |path| yield path }
        else
          glob_pattern(pattern, flags, base) { |path| yield path }
        end
      end
      nil
    end

    alias [] glob

    private

    def glob_pattern(pattern, flags, base)
      is_absolute = pattern.start_with?(File::SEPARATOR)
      base_given = !(base.nil? || base == '')

      unless base_given
        if is_absolute
          longest_real_path = pattern.split(File::SEPARATOR).take_while { |part| part !~ /\*|\?|\[|\{/ }
          base = longest_real_path.join(File::SEPARATOR)
          base = File.split(base).first unless File.directory?(base)
        else
          base = Dir.pwd
        end
      end
      return unless File.directory?(base)

      follow_symlinks = pattern.match?(/(\A|[^*])\*#{File::SEPARATOR}/)
      start_with_dot = pattern.start_with?('.')
      dot_slash = pattern.start_with?('./')
      end_with_slash = pattern.end_with?(File::SEPARATOR)

      # Only a recursive wildcard can cross more separators than the pattern contains.
      relative_pattern = is_absolute ? pattern.delete_prefix(base).delete_prefix('/') : pattern.delete_prefix('./')
      max_depth = relative_pattern.count('/') unless pattern.include?('**')

      recurse =
        lambda do |dir, depth|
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

          yield dir_to_match if File.fnmatch(pattern, dir_to_match, flags)
          return if max_depth && depth > max_depth

          Dir
            .children(File.join(base, dir))
            &.each do |path|
              relative_path = File.join(dir, path)
              relative_path.sub!(%r{^\./}, '') unless dot_slash
              path_to_match = is_absolute ? File.join(base, relative_path) : relative_path
              if File.directory?(File.join(base, relative_path))
                recurse.(relative_path, depth + 1)
              elsif File.fnmatch(pattern, path_to_match, flags)
                yield path_to_match
              end
            end
        rescue Errno::EACCES
          :noop
        end

      recurse.('.', 0)

      nil
    end
  end

  def initialize(path, encoding: nil)
    encoding = encoding.nil? ? Encoding.find('filesystem') : Encoding.find(encoding)
    rust_call!('nat_rust_dir_open', path, encoding)
  end

  def read = rust_call!('nat_rust_dir_read')
  def tell = rust_call!('nat_rust_dir_tell')
  alias pos tell
  def rewind = rust_call!('nat_rust_dir_rewind')

  def seek(position)
    rust_call!('nat_rust_dir_seek', position)
    self
  end

  def pos=(position)
    rust_call!('nat_rust_dir_seek', position)
  end

  def close = rust_call!('nat_rust_dir_close')
  def fileno = rust_call!('nat_rust_dir_fileno')
  def path = rust_call!('nat_rust_dir_get_path')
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
