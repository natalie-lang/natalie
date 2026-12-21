# encoding: utf-8

require 'stringio'
require_relative '../spec_helper'

describe 'StringIO' do
  it 'shares the byte cursor and backing string but closes each handle independently' do
    io = StringIO.new(+'abc')
    copy = io.dup
    other = StringIO.new.reopen(io)
    copy.getc.should == 'a'
    other.getc.should == 'b'
    io.pos.should == 2
    copy.close
    io.string = +'new'
    other.read.should == 'new'
    io.reopen(+'again')
    other.read.should == 'again'
    io.closed?.should == false
  end

  it 'keeps positional reads independent of the shared cursor' do
    io = StringIO.new('abcdef')
    io.pos = 1
    buffer = +''
    io.pread(3, 2, buffer).should equal(buffer)
    buffer.should == 'cde'
    io.pos.should == 1
    -> { io.pread(1, 6) }.should raise_error(EOFError)
  end

  it 'writes long argument lists and converts mixed arguments without repeating a prefix' do
    io = StringIO.new
    io.write('1', '2', '3', '4', '5', '6', '7', '8', '9').should == 9
    io.write('a', 2, 'é').should == 4
    io.rewind
    io.read.should == '123456789a2é'
  end

  it 'checks each handle before reading, writing, and truncating a shared buffer' do
    io = StringIO.new.binmode
    copy = io.dup
    copy.close_write
    -> { copy.write('x') }.should raise_error(IOError)
    -> { copy.truncate(0) }.should raise_error(IOError)
    io.write('abc')
    io.rewind
    io.close_read
    -> { io.read }.should raise_error(IOError)
    copy.read.should == 'abc'
  end

  it 'supports repeated binary writes, including its own backing string' do
    io = StringIO.new.binmode
    io.write("a\0", 'b').should == 3
    io.write(io.string).should == 3
    io.rewind
    io.read.should == "a\0ba\0b".b
    io.pos = 8
    io.write(io.string).should == 6
    io.string.should == "a\0ba\0b\0\0a\0ba\0b".b
    io.truncate(0)
    io.rewind
    io.string.should == ''.b
  end

  it 'skips leading blank lines and chomps the full paragraph separator' do
    io = StringIO.new("\n\nélan\r\n\r\n\nlast\n".freeze).binmode
    first = io.gets('', chomp: true)
    first.encoding.should == Encoding::BINARY
    first.should == 'élan'.b
    io.gets('', chomp: true).should == "last\n"
    io.lineno.should == 2
  end

  describe '#each_byte' do
    it 'splits multibyte characters into individual bytes' do
      str = '😉🤷'
      io = StringIO.new(str)
      io.each_byte.to_a.should == str.bytes
    end
  end

  describe '#read' do
    context 'with a size' do
      it 'raises a TypeError if the size is not an Integer' do
        io = StringIO.new('foobar')
        -> { io.read(:symbol) }.should raise_error(TypeError, 'no implicit conversion of Symbol into Integer')
      end

      it 'raises a TypeError if the size is not an Integer and #to_int does not return an Integer' do
        size = mock('to_int')
        size.should_receive(:to_int).and_return(:symbol)
        io = StringIO.new('foobar')
        -> { io.read(size) }.should raise_consistent_error(
                     TypeError,
                     "can't convert MockObject into Integer (MockObject#to_int gives Symbol)",
                   )
      end
    end

    context 'with a buffer' do
      it 'tries to convert a buffer argument with #to_str' do
        buffer = mock('to_str')
        str = +''
        buffer.should_receive(:to_str).at_least(1).times.and_return(str)
        io = StringIO.new('foobar')
        io.read(nil, buffer)
        buffer.to_str.should == 'foobar'
      end

      it 'clears the buffer on an empty read' do
        buffer = +'buffer'
        io = StringIO.new('foobar')
        io.read(0, buffer).should equal(buffer)
        buffer.should == ''
      end

      it 'clears the buffer on an EOF read' do
        buffer = +'buffer'
        io = StringIO.new('foobar')
        io.read
        io.should.eof?
        io.read(100, buffer).should be_nil
        buffer.should == ''
      end

      it 'raises a TypeError if the buffer is not a String and does not respond to to_str' do
        buffer = mock('')
        io = StringIO.new('foobar')
        -> { io.read(nil, buffer) }.should raise_error(TypeError, 'no implicit conversion of MockObject into String')
      end

      it 'raises a TypeError if the buffer is not a String and #to_str does not return a String' do
        buffer = mock('to_str')
        buffer.should_receive(:to_str).and_return(:symbol)
        io = StringIO.new('foobar')
        -> { io.read(nil, buffer) }.should raise_error(
                     TypeError,
                     "can't convert MockObject to String (MockObject#to_str gives Symbol)",
                   )
      end

      it 'raises an error if no bytes could be read' do
        buffer = mock('')
        io = StringIO.new('foobar')
        -> { io.read(0, buffer) }.should raise_error(TypeError, 'no implicit conversion of MockObject into String')
      end
    end
  end

  describe '#reopen' do
    context 'with a single argument' do
      it 'raises a TypeError if the argument is not a StringIO and does not respond to to_strio' do
        io = StringIO.new('foobar')
        -> { io.reopen(Object.new) }.should raise_error(TypeError, "can't convert Object into StringIO")
      end

      it 'raises a TypeError if the argument is not a StringIO and #to_strio does not return a StringIO' do
        to_strio = mock('to_strio')
        to_strio.should_receive(:to_strio).and_return(:symbol)
        io = StringIO.new('foobar')
        -> { io.reopen(to_strio) }.should raise_error(
                     TypeError,
                     "can't convert MockObject to StringIO (MockObject#to_strio gives Symbol)",
                   )
      end
    end

    context 'with two arguments' do
      it 'raises a TypeError if the argument is not a String and does not respond to to_str' do
        io = StringIO.new('foobar')
        -> { io.reopen(Object.new, IO::RDWR) }.should raise_error(
                     TypeError,
                     'no implicit conversion of Object into String',
                   )
      end

      it 'raises a TypeError if the argument is not a String and #to_str does not return a String' do
        to_str = mock('to_str')
        to_str.should_receive(:to_str).and_return(:symbol)
        io = StringIO.new('foobar')
        -> { io.reopen(to_str, IO::RDWR) }.should raise_error(
                     TypeError,
                     "can't convert MockObject to String (MockObject#to_str gives Symbol)",
                   )
      end
    end
  end
end
