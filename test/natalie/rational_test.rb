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
end
