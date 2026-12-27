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

    def scan(path, encoding: nil, &block)
      open(path, encoding:) { |dir| dir.scan(&block) }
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
    def mkdir(path, mode = 0o777, perm: mode) = rust_call!('nat_rust_dir_mkdir', path, perm)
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

    def [](*patterns, base: nil, sort: true)
      glob(patterns, base: base, sort: sort)
    end

    def glob(patterns, positional_flags = 0, flags: positional_flags, base: nil, sort: true)
      raise ArgumentError, "expected true or false as sort: #{sort.inspect}" if sort != true && sort != false
      flags = flags.to_int if !flags.is_a?(Integer) && flags.respond_to?(:to_int)
      raise TypeError, "no implicit conversion of #{flags.class} into Integer" unless flags.is_a?(Integer)
      base = File.path(base) unless base.nil?
      base = nil if base == ''
      patterns = [patterns] unless patterns.is_a?(Array)
      patterns = patterns.map { |pattern| File.path(pattern) }
      raise ArgumentError, 'nul-separated glob pattern' if patterns.any? { |pat| pat.include?("\0") }

      results = [] unless block_given?
      patterns.each do |pattern|
        encoding = pattern.encoding
        pattern = pattern.encode('UTF-8') if RUBY_PLATFORM.include?('darwin') && !pattern.ascii_only?
        expand_braces(pattern, flags) do |expanded|
          next if expanded.empty?
          Glob
            .new(expanded, flags, base, sort)
            .each do |path|
              path = path.encode(encoding) unless path.encoding == encoding
              if results
                results << path
              else
                yield path
              end
            end
        end
      end
      results
    end

    private

    # Each alternative is its own sorted glob. Expand the leftmost pair
    # first, splitting only at commas belonging to that pair.
    def expand_braces(pattern, flags, &block)
      return yield pattern unless pattern.include?('{')

      depth = 0
      escaped = false
      alternatives = []
      opening = start = nil
      pattern.each_char.with_index do |char, index|
        if escaped
          escaped = false
        elsif char == '\\' && flags & File::FNM_NOESCAPE == 0
          escaped = true
        elsif char == '{'
          if depth.zero?
            opening = index
            start = index + 1
          end
          depth += 1
        elsif char == ',' && depth == 1
          alternatives << pattern[start...index]
          start = index + 1
        elsif char == '}' && depth.positive?
          depth -= 1
          next unless depth.zero?

          alternatives << pattern[start...index]
          alternatives.each do |part|
            expand_braces(pattern[0...opening] + part + pattern[(index + 1)..], flags, &block)
          end
          return
        end
      end
      yield pattern if depth.zero?
    end
  end

  class Glob
    def initialize(pattern, flags, base, sort)
      @prefix = pattern[%r{\A/*}]
      @base = base
      @sort = sort
      @dotmatch = flags & File::FNM_DOTMATCH != 0
      @parts =
        pattern
          .scan(%r{([^/]+)(/*)})
          .map do |name, separator|
            matcher =
              if !separator.empty? && name == '***'
                :follow
              elsif !separator.empty? && name == '**'
                :recursive
              else
                glob_matcher(name, flags)
              end
            [matcher, separator, name.start_with?('.') || @dotmatch]
          end
    end

    def each(&block)
      return yield @prefix if @parts.empty?
      directory = @prefix.empty? ? (@base || '.') : @prefix
      return if @base && @prefix.empty? && !File.directory?(directory)
      ancestors = [] if @parts.any? { |part| part.first == :follow }
      walk(directory, @prefix, [0], false, ancestors, &block)
    end

    private

    def glob_matcher(name, flags)
      escape = flags & File::FNM_NOESCAPE == 0
      return name unless name.match?(/[?*\[\\]/)

      literal = +''
      source = +''
      wildcard = false
      index = 0
      while index < name.size
        char = name[index]
        index += 1
        if escape && char == '\\' && index < name.size
          char = name[index]
          index += 1
        elsif char == '*' || char == '?'
          source << (char == '*' ? '.*' : '.')
          index += 1 while char == '*' && name[index] == '*'
          wildcard = true
          next
        elsif char == '['
          group, index = character_class(name, index, escape)
          return /(?!)/ unless group
          source << group
          wildcard = true
          next
        end
        literal << char
        source << Regexp.escape(char)
      end
      return literal unless wildcard
      Regexp.new("\\A#{source}\\z", Regexp::MULTILINE)
    end

    # Escape class members individually so glob syntax cannot introduce
    # regexp constructs such as nested character classes or intersections.
    def character_class(name, index, escape)
      negate = name[index] == '!' || name[index] == '^'
      index += 1 if negate
      members = +''
      while index < name.size
        if name[index] == ']'
          return negate ? '.' : '(?!)', index + 1 if members.empty?
          return "[#{negate ? '^' : ''}#{members}]", index + 1
        end
        index += 1 if escape && name[index] == '\\'
        first = name[index]
        return unless first
        members << Regexp.escape(first)
        index += 1
        next unless name[index] == '-' && name[index + 1] != ']'

        index += 1
        index += 1 if escape && name[index] == '\\'
        last = name[index]
        return unless last
        # Reversed ranges in a glob match just their endpoints.
        members << '-' if first <= last
        members << Regexp.escape(last)
        index += 1
      end
      nil
    end

    # An index identifies the next component to match. A recursive wildcard
    # can both consume a directory and match zero levels, so several indices
    # can be active in the same directory. Visit each child only once.
    def walk(directory, prefix, indices, descending, ancestors, &block)
      if ancestors
        stat = File.stat(directory)
        identity = [stat.dev, stat.ino]
        cycle = ancestors.include?(identity)
        ancestors = ancestors + [identity]
      end
      active = indices.dup
      active.each do |i|
        next unless @parts[i].first.is_a?(Symbol)
        if i + 1 == @parts.length
          yield prefix unless prefix.empty?
          yield '/' if prefix.empty? && @base
        elsif !active.include?(i + 1)
          active << i + 1
        end
      end

      return if cycle

      literal = @parts[active.first].first
      direct = active.size == 1 && literal.is_a?(String)
      if direct
        entries = [literal]
      else
        entries = children(directory)
        return unless entries
        entries << '.' if !descending && (@dotmatch || (indices.size == 1 && @parts[indices.first].last))
        entries.sort! if @sort
      end

      entries.each do |entry|
        child = nil
        branches = nil
        slash = '/'
        active.each do |i|
          matcher, separator, dot = @parts[i]
          next if !dot && entry.start_with?('.')
          if matcher.is_a?(Symbol)
            next if entry == '.'
            child ||= File.join(directory, entry)
            next unless File.directory?(child)
            next if matcher == :recursive && File.symlink?(child)
            (branches ||= []) << i
          elsif direct || (matcher.is_a?(Regexp) ? matcher.match?(entry) : matcher == entry)
            if separator.empty?
              if direct
                child ||= File.join(directory, entry)
                next unless File.exist?(child) || File.symlink?(child)
              end
              yield prefix + entry
            else
              child ||= File.join(directory, entry)
              next unless File.directory?(child)
              if i + 1 == @parts.size
                yield prefix + entry + separator
              else
                slash = separator
                (branches ||= []) << i + 1
              end
            end
          end
        end
        if branches
          branches.uniq! if branches.size > 1
          walk(child, prefix + entry + slash, branches, !direct, ancestors, &block)
        end
      end
    end

    def children(directory)
      Dir.children(directory)
    rescue Errno::EACCES, Errno::ENOENT, Errno::ENOTDIR
      nil
    end
  end

  private_constant :Glob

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

  def scan
    entries = [] unless block_given?
    rewind
    while (entry = rust_call!('nat_rust_dir_scan'))
      next if entry.first == '.' || entry.first == '..'
      if entries
        entries << entry
      else
        yield(*entry)
      end
    end
    entries
  end

  def each
    return enum_for(:each) { nil } unless block_given?
    rewind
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
