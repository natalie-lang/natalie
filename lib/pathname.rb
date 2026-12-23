class Pathname
  TO_PATH = :to_path
  SEPARATOR_PATH = Regexp.new(File::SEPARATOR)
  SEPARATOR_LIST = File::SEPARATOR

  attr_reader :path

  class << self
    def pwd
      new(Dir.getwd)
    end

    alias getwd pwd
  end

  def initialize(value)
    if value.is_a?(Pathname)
      @path = value.path
      return
    elsif value.respond_to?(:to_path)
      value = value.to_path
    end
    raise TypeError, "no implicit conversion of #{value.class} into String" unless value.is_a?(String)
    raise ArgumentError, 'pathname contains null byte' if value.include?("\0")
    @path = value
  end

  def absolute?
    @path.start_with?(File::SEPARATOR)
  end

  def basename(*args)
    self.class.new(File.basename(@path, *args))
  end

  def children(with_directory = true)
    Dir.children(@path).map { |name| with_directory ? self + name : self.class.new(name) }
  end

  def each_child(with_directory = true, &block)
    return enum_for(:each_child, with_directory) unless block
    children(with_directory).each(&block)
  end

  def dirname
    self.class.new(File.dirname(@path))
  end

  def expand_path(*args)
    self.class.new(File.expand_path(@path, *args))
  end

  def exist? = File.exist?(@path)
  def file? = File.file?(@path)
  def directory? = File.directory?(@path)
  def size = File.size(@path)
  def stat = File.stat(@path)
  def open(*args, **options, &block) = File.open(@path, *args, **options, &block)
  def read(*args, **options) = File.read(@path, *args, **options)

  def empty?
    return Dir.empty?(@path) if File.directory?(@path)
    File.empty?(@path)
  end

  def equal?(other)
    @path == other.path
  end

  def hash
    @path.hash
  end

  def inspect
    "#<#{self.class}:#{@path}>"
  end

  def join(*args)
    return self if args.empty?
    args.reduce(self) { |path, arg| path + arg }
  end

  def parent
    self + '..'
  end

  def realpath(*args)
    self.class.new(File.realpath(@path, *args))
  end

  def relative?
    !absolute?
  end

  def relative_path_from(base)
    base = self.class.new(base)
    raise ArgumentError, "different prefix: #{self} and #{base}" if absolute? != base.absolute?

    destination = clean_components(self)
    origin = clean_components(base)
    while !origin.empty? && origin.first == destination.first
      origin.shift
      destination.shift
    end
    raise ArgumentError, "base has ..: #{base}" if origin.first == '..'

    parts = Array.new(origin.size, '..') + destination
    self.class.new(parts.empty? ? '.' : parts.join(File::SEPARATOR))
  end

  private def clean_components(path)
    parts = []
    path
      .to_s
      .split(File::SEPARATOR)
      .each do |part|
        next if part.empty? || part == '.'
        if part == '..'
          if !parts.empty? && parts.last != '..'
            parts.pop
            next
          end
          next if path.absolute?
        end
        parts << part
      end
    parts
  end

  def root?
    return false if @path.empty?
    @path.chars.all? { |c| c == File::SEPARATOR }
  end

  def sub(pattern, replace)
    self.class.new(path.sub(pattern, replace))
  end

  def to_path
    @path
  end

  def to_s
    @path
  end

  def ==(other)
    other.is_a?(Pathname) && @path == other.path
  end

  # TODO : handle second-path that starts with combinations of '.' and/or '..'
  def +(other)
    secondpath = Pathname.new(other)
    return secondpath if secondpath.absolute?
    return secondpath if @path == '.'
    return self.class.new(@path) if secondpath.path == '.'
    return dirname if secondpath.path == '..' && !%w[. ..].include?(File.basename(@path))

    self.class.new(File.join(@path, secondpath.path))
  end

  alias / +
end

module Kernel
  private def Pathname(arg)
    Pathname.new(arg)
  end
  def self.Pathname(arg)
    Pathname.new(arg)
  end
end
