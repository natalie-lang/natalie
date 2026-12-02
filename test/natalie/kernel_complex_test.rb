require_relative '../spec_helper'

describe 'Kernel.Complex' do
  it 'only accepts true or false as exception argument' do
    -> { Complex('1', exception: nil) }.should raise_error(ArgumentError, 'expected true or false as exception: nil')
    obj = Object.new
    -> { Complex('1', exception: obj) }.should raise_error(ArgumentError, "expected true or false as exception: #{obj}")
  end

  it 'converts both arguments when either component is a string' do
    Complex('1+2i', 3).should eql(Complex(1, 5))
    Complex(1, '4+5i').should eql(Complex(-4, 4))
    Complex('1.0', '2').should eql(Complex(1.0, 2))
    Complex('1', :symbol, exception: false).should be_nil
  end

  it 'parses decimal integers, signed exponents, and fractions exactly where appropriate' do
    Complex('012+008i').should eql(Complex(12, 8))
    Complex('1e+2-3e-3i').should eql(Complex(100.0, -0.003))
    Complex('.5+1e-2/3i').should eql(Complex(0.5, Rational(1, 300)))
    Complex('  1  ').should eql(Complex(1, 0))
    Complex('1@0').should eql(Complex(1, 0.0))
  end

  it 'requires a complete expression for strict conversion and keeps the valid prefix for to_c' do
    Complex('1+2', exception: false).should be_nil
    '1+2'.to_c.should eql(Complex(1, 0))
    '1+2iñ'.to_c.should eql(Complex(1, 2))
    'x1'.to_c.should eql(Complex(0, 0))
    "1\0+2i".to_c.should eql(Complex(1, 0))
    '3@1e+'.to_c.should eql(Complex(3, 0))
    Complex('1/0__', exception: false).should be_nil
    -> { Complex("x\0") }.should raise_error(ArgumentError, 'string contains null byte')
    -> { '1+1/0junk'.to_c }.should raise_error(ZeroDivisionError, 'divided by 0')
  end

  it 'preserves an existing Complex with an exact zero second argument' do
    value = Complex(3, 2)
    Complex(value, Rational(0)).should equal(value)
    Complex(value, 0.0).should eql(Complex(3.0, 2.0))
  end

  it 'uses the conversion policy for Complex arguments with an inexact zero imaginary part' do
    value = Complex(2, 0.0)
    Complex(1, value).should eql(Complex(1, 2))
    Complex(1, value, exception: false).should be_nil
    Complex(value, value).should eql(Complex(2, 2))
    Complex(value, value, exception: false).should be_nil
  end

  it 'requires to_c to return a Complex' do
    operand = Object.new
    operand.define_singleton_method(:to_c) { 7 }
    -> { Complex(operand) }.should raise_error(TypeError, "can't convert Object to Complex (Object#to_c gives Integer)")
    Complex(operand, exception: false).should be_nil
  end

  it 'applies exception: false to the to_c callback' do
    operand = Object.new
    operand.define_singleton_method(:to_c) { raise 'conversion failed' }
    -> { Complex(operand) }.should raise_error(RuntimeError, 'conversion failed')
    Complex(operand, exception: false).should be_nil

    operand.define_singleton_method(:to_c) { throw :conversion, :jump }
    catch(:conversion) { Complex(operand) }.should == :jump
    catch(:conversion) { Complex(operand, exception: false) }.should be_nil
  end

  it 'does not accept anything nun-numeric after the real integer part' do
    -> { Complex('1a') }.should raise_error(ArgumentError, 'invalid value for convert(): "1a"')
    -> { Complex('+1a') }.should raise_error(ArgumentError, 'invalid value for convert(): "+1a"')
    -> { Complex('-1a') }.should raise_error(ArgumentError, 'invalid value for convert(): "-1a"')
  end

  it 'does not accept anything nun-numeric after the real float part' do
    -> { Complex('1.0a') }.should raise_error(ArgumentError, 'invalid value for convert(): "1.0a"')
    -> { Complex('+1.0a') }.should raise_error(ArgumentError, 'invalid value for convert(): "+1.0a"')
    -> { Complex('-1.0a') }.should raise_error(ArgumentError, 'invalid value for convert(): "-1.0a"')
    -> { Complex('1.a') }.should raise_error(ArgumentError, 'invalid value for convert(): "1.a"')
    -> { Complex('+1.a') }.should raise_error(ArgumentError, 'invalid value for convert(): "+1.a"')
    -> { Complex('-1.a') }.should raise_error(ArgumentError, 'invalid value for convert(): "-1.a"')
  end

  it 'does not accept two dots in the real part' do
    -> { Complex('1.0.') }.should raise_error(ArgumentError, 'invalid value for convert(): "1.0."')
    -> { Complex('1..0') }.should raise_error(ArgumentError, 'invalid value for convert(): "1..0"')
  end

  it "accepts an 'e' only once per numeric part" do
    -> { Complex('1e2e3') }.should raise_error(ArgumentError, 'invalid value for convert(): "1e2e3"')
    -> { Complex('1e2e3+1i') }.should raise_error(ArgumentError, 'invalid value for convert(): "1e2e3+1i"')
    -> { Complex('1+1e2e3i') }.should raise_error(ArgumentError, 'invalid value for convert(): "1+1e2e3i"')
  end

  it 'ignores whitespace' do
    Complex("\t1").should == 1
    Complex("\n1").should == 1
    Complex("\v1").should == 1
    Complex("\f1").should == 1
    Complex("\r1").should == 1
  end

  it 'stops on non-printable ascii chars' do
    -> { Complex("\x001".b) }.should raise_error(ArgumentError, 'string contains null byte')
    (Array(0x01..0x08) + Array(0x0E..0x1F) + [0x7F]).each do |c|
      -> { Complex("#{c.chr(Encoding::ASCII_8BIT)}1") }.should raise_error(
                   ArgumentError,
                   /invalid value for convert\(\):/,
                 )
    end
  end
end
