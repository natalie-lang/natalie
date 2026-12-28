# skip-ruby
# These methods require Ruby 4.1, newer than the host Ruby.
require_relative '../spec_helper'

describe 'String bit regions' do
  it 'checks the size after coercing the value of an open-ended write' do
    string = 'a'.dup
    value = Object.new
    value.define_singleton_method(:to_int) do
      string.replace('ab')
      256
    end
    string.bit_put(0.., value)
    string.bytes.should == [0, 1]
  end

  it 'reports the requested offset, length or range in errors' do
    string = 'a'.dup
    -> { string.bit_put(4, 8, 0) }.should raise_error(IndexError, 'bit offset 4 with length 8 out of string')
    -> { string.bit_get(-1) }.should raise_error(IndexError, 'bit offset -1 out of string')
    -> { string.bit_index(0, -1..) }.should raise_error(IndexError, 'bit range -1.. out of string')
  end

  it 'avoids expanding large integers in bit errors' do
    string = 'a'.dup
    -> { string.bit_put(0, 8, 2**100) }.should raise_error(RangeError, 'bignum out of 8-bit range')
    -> { string.bit_index(2**100) }.should raise_error(ArgumentError, 'expected 0 or 1 as bit')
    -> { string.bit_get(0..2**100) }.should raise_error(ArgumentError, 'bit range out of representable range')
  end
end
