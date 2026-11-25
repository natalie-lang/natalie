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
end
