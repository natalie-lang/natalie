require_relative '../spec_helper'

describe 'Kernel.Integer' do
  it 'only accepts true or false as exception argument' do
    -> { Integer('1', exception: nil) }.should raise_error(ArgumentError, 'expected true or false as exception: nil')
    obj = Object.new
    -> { Integer('1', exception: obj) }.should raise_error(ArgumentError, "expected true or false as exception: #{obj}")
  end

  it 'Does not accept a any whitespace after a sign mark' do
    -> { Integer("+\x001".b) }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\x001"')
    -> { Integer("+\t1") }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\t1"')
    -> { Integer("+\n1") }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\n1"')
    -> { Integer("+\v1") }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\v1"')
    -> { Integer("+\f1") }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\f1"')
    -> { Integer("+\r1") }.should raise_error(ArgumentError, 'invalid value for Integer(): "+\\r1"')
    -> { Integer('+ 1') }.should raise_error(ArgumentError, 'invalid value for Integer(): "+ 1"')
  end

  it 'does not accept only a sign mark' do
    -> { Integer('+') }.should raise_error(ArgumentError, 'invalid value for Integer(): "+"')
    -> { Integer('-') }.should raise_error(ArgumentError, 'invalid value for Integer(): "-"')
  end

  it 'accepts multiple zeroes' do
    Integer('000').should == 0
  end

  it 'interprets leading zeroes as octal' do
    Integer('010').should == 8
    Integer('0010').should == 8
  end

  it 'strips leading zeroes with explicit base argument' do
    Integer('010', 2).should == 2
    Integer('010', 8).should == 8
    Integer('010', 10).should == 10
    Integer('0010', 2).should == 2
    Integer('0010', 8).should == 8
    Integer('0010', 10).should == 10
  end

  it 'uses a negative radix as the fallback when no prefix is present' do
    Integer('11', -2).should == 3
    Integer('010', -2).should == 8
    Integer('0x10', -2).should == 16
  end

  it 'distinguishes radix validation from conversion failure' do
    -> { Integer('11', 37, exception: false) }.should raise_error(ArgumentError, 'invalid radix 37')
    -> { Integer('11', 1 << 32, exception: false) }.should raise_error(
                 RangeError,
                 "integer 4294967296 too big to convert to 'int'",
               )
    Integer(11, 10, exception: false).should be_nil
    Integer(11, 0, exception: false).should == 11
  end

  it 'falls back to to_i after a failed to_int and protects to_i with exception: false' do
    value = Object.new
    value.define_singleton_method(:to_int) { raise 'implicit conversion failed' }
    value.define_singleton_method(:to_i) { 42 }
    Integer(value).should == 42

    value.define_singleton_method(:to_i) { throw :conversion, :jump }
    catch(:conversion) { Integer(value) }.should == :jump
    catch(:conversion) { Integer(value, exception: false) }.should be_nil
  end
end
