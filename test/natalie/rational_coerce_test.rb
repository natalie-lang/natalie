# skip-ruby
# MRI 4.0.9 returns an unnormalized Rational for this coercion, and
# comparing it crashes the interpreter.

require_relative '../spec_helper'

describe 'Rational#coerce' do
  it 'coerces a Complex with Rational parts and an exact zero imaginary part' do
    value = Rational(3, 4)
    value.coerce(Complex(Rational(2, 3), Rational(0))).should eql([Rational(2, 3), value])
  end
end
