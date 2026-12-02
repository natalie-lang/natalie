# skip-ruby
# MRI 4.0.9 overwrites the source before copying when it is the receiver and
# starts after the replaced range.

require_relative '../spec_helper'

describe 'String#bytesplice' do
  it 'copies a later overlapping source from the receiver before replacing' do
    string = +"a\x00bc"
    string.bytesplice(0, 1, string, 1, 2).should equal(string)
    string.bytes.should == [0, 98, 0, 98, 99]
  end
end
