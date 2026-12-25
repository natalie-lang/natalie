require_relative '../spec_helper'
require_relative '../../spec/core/io/fixtures/classes'

describe 'IO.popen' do
  it 'rejects embedded null bytes in the mode' do
    -> { IO.popen('true', "r\0suffix") {} }.should raise_error(ArgumentError, 'string contains null byte')
  end

  it 'inherits the parent process group by default' do
    IO.popen('cat', 'w') { |io| Process.getpgid(io.pid).should == Process.getpgrp }
  end
end

describe 'IO.sysopen' do
  it 'rejects embedded null bytes in paths' do
    -> { IO.open(IO.sysopen("#{__FILE__}\0suffix")) {} }.should raise_error(
                 ArgumentError,
                 'path name contains null byte',
               )
  end
end

describe 'IO#reopen' do
  it 'rejects embedded null bytes in a coerced path' do
    path = mock('path')
    path.should_receive(:to_path).and_return("#{__FILE__}\0suffix")
    File.open(__FILE__) do |io|
      -> { io.reopen(path) }.should raise_error(ArgumentError, 'path name contains null byte')
    end
  end
end

describe 'IO#eof?' do
  it 'waits for a pipe writer and leaves the first byte available for gets' do
    IO.pipe do |reader, writer|
      thread = Thread.new { reader.eof? }
      Thread.pass until thread.stop?
      writer.puts 'hello'
      writer.close
      thread.value.should == false
      reader.gets.should == "hello\n"
      reader.eof?.should == true
    end
  end
end

describe 'IO#gets' do
  before :each do
    @name = tmp('io_gets')
    File.open(@name, 'w') do |fh|
      fh.write('.' * 2050 + "\n")
      fh.write(':' * 2500 + "\n")
    end
    @io = File.open(@name)
  end

  after :each do
    @io.close
    rm_r @name
  end

  it 'can read lines larger than our block size (1024)' do
    @io.gets.should == '.' * 2050 + "\n"
    @io.gets.should == ':' * 2500 + "\n"
    @io.gets.should be_nil
  end
end

describe 'File line iteration' do
  it 'preserves long lines and separators that cross read boundaries' do
    name = tmp('long_lines')
    first = 'a' * 1023 + "\u00e9" + 'b' * 1500
    File.write(name, "#{first}\nlast")
    File.readlines(name).should == ["#{first}\n", 'last']

    prefix = 'c' * 1023
    File.write(name, "#{prefix}::last")
    File.foreach(name, '::').to_a.should == ["#{prefix}::", 'last']
  ensure
    rm_r name
  end
end

describe 'IO#ungetbyte' do
  before :each do
    @name = tmp('io_ungetbyte')
    @io = File.open(@name, 'a+')
  end

  after :each do
    @io.close
    rm_r @name
  end

  it 'converts negative values to positive bytes' do
    @io.ungetbyte(-50)
    @io.getbyte.should == 256 - 50
  end

  it 'supports negative values over 255' do
    @io.ungetbyte(-256)
    @io.getbyte.should == 0
  end

  it 'does things with big negative values' do
    @io.ungetbyte(-400)
    @io.getbyte.should == [-400].pack('C').ord

    @io.ungetbyte(-12_345_678)
    @io.getbyte.should == [-12_345_678].pack('C').ord
  end
end

describe 'IO#pos' do
  # There is little in the officials specs about interactions of buffered reads
  # with other methods. These tests add a bit more of an integration testing
  # level.
  context 'Buffered IO and interactions with other methods' do
    before :each do
      @name = tmp('io_gets')
      File.open(@name, 'w') { |fh| fh.write('.' * 200) }
      @io = File.open(@name)
    end

    after :each do
      @io.close
      rm_r @name
    end

    it 'can be negative' do
      @io.ungetbyte(0x30)
      @io.ungetbyte(0x31)
      @io.pos.should == -2
    end
  end
end

describe 'IO#pos=' do
  # There is little in the officials specs about interactions of buffered reads
  # with other methods. These tests add a bit more of an integration testing
  # level.
  context 'Buffered IO and interactions with other methods' do
    before :each do
      @name = tmp('io_gets')
      File.open(@name, 'w') { |fh| fh.write('.' * 200) }
      @io = File.open(@name)
    end

    after :each do
      @io.close
      rm_r @name
    end
    it 'cannot be set to negative values' do
      @io.ungetbyte(0x30)
      @io.ungetbyte(0x31)
      -> { @io.pos = -1 }.should raise_error(Errno::EINVAL, /Invalid argument/)
    end

    it 'completely resets the IO buffer' do
      @io.read(2)
      @io.ungetbyte(0x30)
      @io.ungetbyte(0x31)
      @io.pos = 1
      @io.getbyte.should == '.'.ord
    end
  end
end

describe 'IO#read' do
  # There is little in the officials specs about interactions of buffered reads
  # with other methods. These tests add a bit more of an integration testing
  # level.
  context 'Buffered reads and interactions with other methods' do
    before :each do
      file = File.join(__dir__, '../../spec/core/io/fixtures/lines.txt')
      @lines = File.read(file)
      @io = File.open(file, 'r')
    end

    after :each do
      @io.close if @io && !@io.closed?
    end

    it 'reads the buffer filled by ungetbyte with a limit' do
      @io.ungetbyte('X'.ord)
      @io.ungetbyte('Y'.ord)
      @io.ungetbyte('Z'.ord)

      @io.read(2).should == 'ZY'
      @io.read(3).should == "X#{@lines[0, 2]}"
    end

    it 'reads the buffer filled by ungetbyte' do
      @io.ungetbyte('X'.ord)
      @io.ungetbyte('Y'.ord)
      @io.ungetbyte('Z'.ord)

      @io.read(2).should == 'ZY'
      @io.read.should == "X#{@lines}"
    end
  end
end

describe 'IO#close' do
  it 'does not actually close underlying stdin FD' do
    fd = IO.for_fd($stdin.fileno)
    fd.close
    IO.for_fd($stdin.fileno).closed?.should == false
  end

  it 'does not actually close underlying stdout FD' do
    fd = IO.for_fd($stdout.fileno)
    fd.close
    IO.for_fd($stdout.fileno).closed?.should == false
  end

  it 'does not actually close underlying stderr FD' do
    fd = IO.for_fd($stderr.fileno)
    fd.close
    IO.for_fd($stderr.fileno).closed?.should == false
  end
end

describe 'IO.select' do
  it 'delivers an interrupt to its reader even with other selectors waiting' do
    IO.pipe do |reader, writer|
      IO.pipe do |other, release|
        target =
          Thread.new do
            reader.gets
          rescue RuntimeError => error
            error.message
          end
        Thread.pass until target.stop?
        selectors = Array.new(4) { Thread.new { IO.select([other]) } }
        begin
          Thread.pass until selectors.all?(&:stop?)
          target.raise 'interrupted'
          target.join(2).should == target
          target.value.should == 'interrupted'
        ensure
          writer.write("\n")
          release.write("\n")
          selectors.each(&:join)
          target.join
        end
      end
    end
  end

  it 'keeps the original timeout when unrelated descriptors close' do
    IO.pipe do |reader, writer|
      waiter = Thread.new { IO.select([reader], nil, nil, 0.05) }
      begin
        50.times do
          break if waiter.join(0.005)
          IO.pipe { |r, w| w.close }
        end
        waiter.alive?.should == false
        waiter.value.should == nil
      ensure
        writer.close
        waiter.join
      end
    end
  end

  it 'rejects a NaN timeout even when a descriptor is ready' do
    IO.pipe do |reader, writer|
      writer.write('ready')
      -> { IO.select([reader], nil, nil, Float::NAN) }.should raise_error(RangeError, 'NaN out of Time range')
    end
  end
end
