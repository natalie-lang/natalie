# skip-ruby
# Natalie implements IO::Buffer#to_s as a byte copy. MRI returns a description.
require_relative '../spec_helper'

describe 'IO::Buffer locking' do
  it 'keeps the lock flag internal' do
    IO::Buffer.const_defined?(:LOCKED, false).should == false
  end
end

describe 'IO::Buffer#to_s' do
  it 'rejects a slice after its parent is freed' do
    buffer = IO::Buffer.new(IO::Buffer::PAGE_SIZE, IO::Buffer::MAPPED)
    buffer.set_string('abcd')
    slice = buffer.slice(1, 2)
    slice.to_s.should == 'bc'
    buffer.free
    -> { slice.to_s }.should raise_error(IO::Buffer::InvalidatedError)
  end

  it 'rejects a buffer after its backing string shrinks' do
    string = +'abcd'
    IO::Buffer.for(string) do |buffer|
      string.clear
      buffer.valid?.should == false
      -> { buffer.to_s }.should raise_error(IO::Buffer::InvalidatedError)
    end
  end
end
