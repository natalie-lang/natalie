require 'tmpdir'

class Tempfile
  class << self
    def create(*args, **kwargs, &block)
      if block_given?
        begin
          tmpfile = new(*args, **kwargs, &block)
          yield(tmpfile.instance_variable_get(:@tmpfile))
        ensure
          tmpfile.close!
        end
      else
        new(*args, **kwargs, &block).instance_variable_get(:@tmpfile)
      end
    end

    def open(*args, **kwargs)
      if block_given?
        begin
          tempfile = new(*args, **kwargs)
          yield(tempfile)
        ensure
          tempfile.close
        end
      else
        new(*args, **kwargs)
      end
    end
  end

  def initialize(basename = nil, tmpdir = nil, **kwargs)
    suffix = ''
    if basename.nil?
      basename = ''
    elsif !basename.is_a?(String) && basename.respond_to?(:to_str)
      basename = basename.to_str
    elsif basename.is_a?(Array)
      parts = basename
      basename = parts[0]
      if parts.size >= 2
        suffix = String.try_convert(parts[1])
        raise ArgumentError, "unexpected suffix: #{parts[1].inspect}" unless suffix
      end
    end
    raise ArgumentError, "unexpected prefix: #{basename.inspect}" unless basename.is_a?(String)

    if tmpdir.nil?
      tmpdir = Dir.tmpdir
    elsif !tmpdir.is_a?(String)
      raise TypeError, "no implicit conversion of #{tmpdir.class} into String"
    end

    flags = File::RDWR | File::CREAT | File::EXCL
    flags = kwargs.delete(:mode) | flags if kwargs.key?(:mode)
    loop do
      path = File.join(tmpdir, "#{basename}#{Random.urandom(6).unpack1('H*')}#{suffix}")
      @tmpfile = File.open(path, flags, 0o600, **kwargs)
      break
    rescue Errno::EEXIST
      next
    end
  end

  def close(unlink_now = false)
    @tmpfile.close
    unlink if unlink_now
  end

  def close!
    close(true)
  end

  def _close
    @tmpfile.close
  end
  protected :_close

  def path
    return nil unless File.exist?(@tmpfile.path)
    @tmpfile.path
  end

  def size
    path = self.path
    if path
      File.size(path)
    elsif !closed?
      @tmpfile.size
    else
      raise Errno::ENOENT, 'No such file or directory'
    end
  end
  alias length size

  def unlink
    File.unlink(@tmpfile.path) if File.exist?(@tmpfile.path)
  end
  alias delete unlink

  (File.public_instance_methods - public_instance_methods).each do |method|
    define_method(method) { |*args, **kwargs, &block| @tmpfile.public_send(method, *args, **kwargs, &block) }
  end
end
