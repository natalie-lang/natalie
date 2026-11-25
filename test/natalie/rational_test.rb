require_relative '../spec_helper'

describe 'rational' do
  it 'rejects a zero denominator before reducing the integer arguments' do
    -> { Rational(0, 0) }.should raise_error(ZeroDivisionError, 'divided by 0')
    Rational(0, -(1 << 96)).should eql(Rational(0, 1))
  end

  it 'transforms rational lit to rational object' do
    1r.should == Rational(1)
    -1r.should == Rational(-1)
    (2 / 3r).should == Rational(2, 3)
    (-2 / 3r).should == Rational(-2, 3)
    (2 / -3r).should == Rational(2, -3)

    reduced = 20 / 6r
    reduced.numerator.should == 10
    reduced.denominator.should == 3
  end

  it 'rounds and truncates bignum fractions without losing their low digits' do
    whole = 1 << 120
    almost = Rational(whole * 3 - 1, 3)
    almost.floor.should eql(whole - 1)
    almost.ceil.should eql(whole)
    (-almost).to_i.should eql(1 - whole)
    (-almost).truncate.should eql(1 - whole)
    Rational(1, 3).truncate(30).should eql(Rational((10**30 - 1) / 3, 10**30))
  end

  it 'rounds a fraction across decimal boundaries at negative precision' do
    value = Rational(10_001, 1000)
    value.ceil(-1).should eql(20)
    (-value).floor(-1).should eql(-20)
  end

  it 'keeps exact terminating fractions at large positive precision' do
    value = Rational(1, (1 << 90) * 125)
    value.round(2_097_171).should eql(value)
  end

  it 'keeps large arithmetic results reduced with a positive denominator' do
    scale = 1 << 100
    left = Rational(1, scale)
    right = Rational(-3, scale)
    (left + right).should eql(Rational(-1, scale / 2))
    (left - right).should eql(Rational(1, scale / 4))
    (left * right).should eql(Rational(-3, scale**2))
    left.quo(right).should eql(Rational(-1, 3))
    -> { left / Rational(0) }.should raise_error(ZeroDivisionError, 'divided by 0')
  end

  it 'preserves Rational powers for exact exponents and identity bases' do
    (Rational(-2, 3)**Rational(-3)).should eql(Rational(-27, 8))
    (Rational(0)**Rational(1, 2)).should eql(Rational(0))
    (Rational(1)**Rational(-1, 2)).should eql(Rational(1))
  end

  it 'propagates a throw from the arithmetic coercion callback' do
    operand = Object.new
    calls = []
    operand.define_singleton_method(:coerce) do |receiver|
      throw :coercion_exit, receiver
    ensure
      calls << :ensure
    end
    value = Rational(3, 4)
    catch(:coercion_exit) { value * operand }.should eql(value)
    calls.should == [:ensure]
  end

  it 'compares large fractions exactly and uses Float precision for mixed comparison' do
    base = 1 << 100
    left = Rational(base + 1, base)
    right = Rational(base + 2, base + 1)
    (left <=> right).should == 1
    (left == right).should == false
    (left <=> 1).should == 1
    (left <=> 1.0).should == 0
    (left == 1.0).should == true
    (left <=> Float::NAN).should be_nil
    (left == Float::NAN).should == false
  end

  it 'treats nil from comparison coercion as an unordered result' do
    operand = Object.new
    operand.define_singleton_method(:coerce) { |_| nil }
    (Rational(3, 4) <=> operand).should be_nil
    operand.define_singleton_method(:coerce) { |_| false }
    -> { Rational(3, 4) <=> operand }.should raise_error(TypeError, 'coerce must return [x, y]')
  end

  it 'coerces Complex operands with an exact zero imaginary part to Rationals' do
    value = Rational(3, 4)
    value.coerce(Complex(2, 0)).should eql([Rational(2), value])
    value.coerce(Complex(0.5, 0)).should eql([Rational(1, 2), value])
    value.coerce(Complex(Rational(2, 3), Rational(0))).should eql([Rational(2, 3), value])
    value.coerce(Complex(2, 0.0)).should eql([Complex(2, 0.0), Complex(value, 0)])
    value.coerce(Complex(2, 1)).should eql([Complex(2, 1), Complex(value, 0)])
  end

  it 'formats and serializes both bignum components' do
    numerator = -(1 << 150)
    denominator = (1 << 140) + 1
    value = Rational(numerator, denominator)
    text = "#{numerator}/#{denominator}"

    value.to_s.should == text
    value.inspect.should == "(#{text})"
    value.to_s.encoding.should == Encoding::US_ASCII
    value.inspect.encoding.should == Encoding::US_ASCII
    value.send(:marshal_dump).should eql([numerator, denominator])
    Marshal.load(Marshal.dump(value)).should eql(value)
  end

  it 'clips integer iteration at the exact Rational endpoint' do
    bound = Rational(9, 4)
    0.upto(bound).to_a.should eql([0, 1, 2])
    4.downto(bound).to_a.should eql([4, 3])
    0.downto(-bound).to_a.should eql([0, -1, -2])
    -4.upto(-bound).to_a.should eql([-4, -3])
  end

  it 'keeps both bignum components alive through garbage collection' do
    value = Fiber.new { Rational(-(1 << 150), (1 << 140) + 1) }.resume
    3.times { GC.start }
    value.numerator.should eql(-(1 << 150))
    value.denominator.should eql((1 << 140) + 1)
  end

  it 'divides two Rational arguments without rounding through Float' do
    denominator = (1 << 100) + 1
    Rational(Rational(1, denominator), Rational(2, denominator)).should eql(1 / 2r)
    Rational(Complex(3, 2), Complex(4, 1)).should eql(Complex(14 / 17r, 5 / 17r))
  end

  it 'uses custom Rational and Integer conversions with exception: false' do
    rational = Object.new
    rational.define_singleton_method(:to_r) { 2 / 3r }
    integer = Object.new
    integer.define_singleton_method(:to_int) { 2 }
    Rational(rational, integer, exception: false).should eql(1 / 3r)

    rational.define_singleton_method(:to_r) { raise 'could not convert' }
    -> { Rational(rational) }.should raise_error(RuntimeError, 'could not convert')
    Rational(rational, exception: false).should be_nil
    -> { Rational(1, exception: nil) }.should raise_error(ArgumentError, 'expected true or false as exception: nil')
  end
end
