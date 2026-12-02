require_relative '../spec_helper'

describe 'complex' do
  it 'does not order non-real complex values against real numbers' do
    (Complex(1, 2) <=> 0).should be_nil
  end

  it 'can be created with bi syntax' do
    r = 3i
    r.should be_kind_of(Complex)
    r.real.should == 0
    r.imaginary.should == 3
  end

  it 'can be created with a+bi syntax' do
    r = 2 + 3i
    r.should be_kind_of(Complex)
    r.real.should == 2
    r.imaginary.should == 3
  end

  it 'can be created with Kernel#Complex' do
    r = Complex(0, 3)
    r.should be_kind_of(Complex)
    r.real.should == 0
    r.imaginary.should == 3
  end

  it 'retains both components across garbage collection' do
    value = Fiber.new { Complex(Rational(1, (1 << 140) + 1), -(1 << 150)) }.resume
    3.times { GC.start }
    value.real.should eql(Rational(1, (1 << 140) + 1))
    value.imaginary.should eql(-(1 << 150))
    value.imag.should eql(value.imaginary)
  end

  it 'uses exact quotients when dividing integer components' do
    (Complex(3, 2) / Complex(4, 1)).should eql(Complex(14 / 17r, 5 / 17r))
  end

  it 'requires an exact zero imaginary component for Float conversion' do
    value = Complex(2, Rational(1, 1 << 1500))
    -> { value.to_f }.should raise_error(RangeError)
    Complex(2, Rational(0)).to_f.should eql(2.0)
  end

  it 'does not have Comparable mixin more than once' do
    Complex.ancestors.count(Comparable).should == 1
  end
end
