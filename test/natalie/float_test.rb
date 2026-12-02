require_relative '../spec_helper'

describe 'float' do
  it 'transforms high floats to infinity' do
    1e1020.should == Float::INFINITY
    (-1e1020).should == -Float::INFINITY
  end

  describe 'Kernel.Float' do
    it 'validates custom conversion results and honors private to_f' do
      operand = Object.new
      operand.define_singleton_method(:to_f) { 7 }
      -> { Float(operand) }.should raise_error(TypeError, "can't convert Object to Float (Object#to_f gives Integer)")
      Float(operand, exception: false).should be_nil

      operand.define_singleton_method(:to_f) { 7.0 }
      operand.singleton_class.send(:private, :to_f)
      Float(operand).should eql(7.0)
    end

    it 'suppresses conversion callback exits with exception: false' do
      operand = Object.new
      operand.define_singleton_method(:to_f) { raise 'conversion failed' }
      -> { Float(operand) }.should raise_error(RuntimeError, 'conversion failed')
      Float(operand, exception: false).should be_nil
      Float(Complex(2, Rational(1, 1 << 1500)), exception: false).should be_nil

      operand.define_singleton_method(:to_f) { throw :conversion, :jump }
      catch(:conversion) { Float(operand) }.should == :jump
      catch(:conversion) { Float(operand, exception: false) }.should be_nil
    end

    it 'reports embedded null bytes in strict string conversion' do
      -> { Float("12\0") }.should raise_error(ArgumentError, 'string for Float contains null byte')
      Float("12\0", exception: false).should be_nil
      "12\0".to_f.should eql(12.0)
    end
  end

  describe '#==' do
    it 'compares with bignums' do
      1124000727777607680000.0.should == 1_124_000_727_777_607_680_000
    end
  end

  describe 'ordering' do
    it 'compares Integers without rounding them to Float' do
      [53, 100].each do |exponent|
        integer = 2**exponent
        number = integer.to_f
        (number == integer).should == true
        (number == integer + 1).should == false
        (number <=> integer + 1).should == -1
        (number < integer + 1).should == true
        (-number > -integer - 1).should == true
      end
      (-0.75 <=> 0).should == -1
    end

    it 'leaves incomparable values unordered' do
      (Float::INFINITY <=> Float::NAN).should == nil
      (Float::INFINITY <=> Object.new).should == nil
      (Float::INFINITY <=> 2**1024).should == 1
      (Float::NAN <= 2**1024).should == false
    end

    it 'compares a replacement Float and Integer supplied by coerce' do
      operand = Object.new
      def operand.coerce(_)
        [1.0, 2]
      end

      (10.0 <=> operand).should == -1
      (10.0 < operand).should == true
    end
  end

  describe '#**' do
    it 'raises to a power' do
      (2.2**3).should be_close(10.648, TOLERANCE)
    end

    it 'keeps integral powers of negative Floats real' do
      ((-2.0)**2.0).should eql(4.0)
      ((-2.0)**Rational(3, 1)).should eql(-8.0)
      ((-2.0)**Float::INFINITY).should == Float::INFINITY
    end

    it 'handles the imaginary axis without squaring the base' do
      result = (-Float::MAX)**0.5
      result.real.should == 0.0
      (result.imaginary / Math.sqrt(Float::MAX)).should be_close(1.0, TOLERANCE)
      ((-Float::INFINITY)**1.5).should == Complex(0.0, -Float::INFINITY)
      ((-1.0)**((2**40) + 0.5)).should == Complex(0.0, 1.0)
    end

    it 'retains the small real component next to the imaginary axis' do
      exponent = 0.5.prev_float
      result = (-1.0)**exponent
      result.real.should > 0.0
      # MRI's complex power can round the phase differently depending on libm.
      (result.real / ((0.5 - exponent) * Math::PI)).should be_close(1.0, TOLERANCE) if RUBY_ENGINE == 'natalie'
    end

    it 'uses a replacement base after coercion' do
      operand = Object.new
      def operand.coerce(_)
        [-4.0, 0.5]
      end

      (10.0**operand).should == Complex(0.0, 2.0)
    end
  end

  describe 'arithmetic coercion' do
    it 'uses both replacement Floats supplied by coerce' do
      operand = Object.new
      def operand.coerce(value)
        raise unless value == 10.0
        GC.start
        [7.0, 2.0]
      end

      { :+ => 9.0, :- => 5.0, :* => 14.0, :/ => 3.5, :quo => 3.5, :fdiv => 3.5 }.each do |method, expected|
        10.0.send(method, operand).should == expected
      end
    end

    it 'requires coerce to return a pair' do
      operand = Object.new
      [[], [2.0], [7.0, 2.0, 3.0], nil].each do |result|
        operand.define_singleton_method(:coerce) { |_| result }
        -> { 10.0 - operand }.should raise_error(TypeError, 'coerce must return [x, y]')
      end
    end

    it 'propagates a throw through arithmetic and runs ensure' do
      events = []
      operand = Object.new
      operand.define_singleton_method(:coerce) do |_|
        throw :coercion_exit, :payload
      ensure
        events << :ensure
      end

      catch(:coercion_exit) { 10.0 * operand }.should == :payload
      events.should == [:ensure]
    end
  end

  describe '#divmod and #modulo' do
    it 'uses the remainder to recover the quotient near a rounding boundary' do
      quotient, remainder = 1.0.divmod(0.1)
      quotient.should == 9
      remainder.should == 1.0 % 0.1
      Float::MAX.divmod(1.0).should == [Float::MAX.to_i, 0.0]
    end

    it 'preserves signed zero and accounts for the sign of an infinite divisor' do
      (1.0 / (-0.0).modulo(-Float::INFINITY)).should == -Float::INFINITY
      (-2.0).divmod(-Float::INFINITY).should == [0, -2.0]
      2.0.divmod(-Float::INFINITY).should == [-1, -Float::INFINITY]
      (-2.0).modulo(Float::INFINITY).should == Float::INFINITY
      smallest = 0.0.next_float
      smallest.divmod(-0.1).should == [0, smallest]
      -> { Float::NAN.divmod(0.0) }.should raise_error(ZeroDivisionError, 'divided by 0')
    end

    it 'uses both replacement operands and coerces only once per operation' do
      calls = []
      operand = Object.new
      operand.define_singleton_method(:coerce) do |number|
        calls << number
        [7.0, 2]
      end

      (10.0 % operand).should == 1.0
      10.0.divmod(operand).should == [3, 1.0]
      calls.should == [10.0, 10.0]
    end
  end

  describe '#to_r' do
    it 'returns a rational' do
      2.0.to_r.should == Rational(2, 1)
      2.5.to_r.should == Rational(5, 2)
      -0.75.to_r.should == Rational(-3, 4)
      0.0.to_r.should == Rational(0, 1)
      0.3.to_r.should == Rational(5_404_319_552_844_595, 18_014_398_509_481_984)
    end

    it 'reduces the exact binary fraction, including subnormal values' do
      smallest = 0.0.next_float
      smallest.numerator.should == 1
      smallest.denominator.should == 1 << 1074
      (-smallest).to_r.should == Rational(-1, 1 << 1074)
      (-0.0).to_r.should == Rational(0, 1)
      Float::MAX.denominator.should == 1
      Float::MAX.numerator.should == ((1 << 53) - 1) << 971
    end

    it 'exposes the components of non-finite Floats without converting them' do
      Float::NAN.numerator.should equal(Float::NAN)
      Float::INFINITY.denominator.should == 1
      -> { Float::NAN.to_r }.should raise_error(FloatDomainError, 'NaN')
      -> { (-Float::INFINITY).to_r }.should raise_error(FloatDomainError, '-Infinity')
    end

    it 'converts Float operands before dividing in Kernel.Rational' do
      Rational(0.1, exception: false).should == 0.1.to_r
      Rational(0.1, 0.3).should == Rational(3_602_879_701_896_397, 10_808_639_105_689_190)
      Rational(1, 0.3).should == 1 / 0.3.to_r
      -> { Rational(1, Float::INFINITY, exception: false) }.should raise_error(FloatDomainError, 'Infinity')
    end
  end

  describe 'unary conversion' do
    it 'preserves the NaN receiver for identity operations' do
      value = Float::NAN
      value.to_f.should equal(value)
      value.send(:+@).should equal(value)
    end

    it 'truncates huge Floats to exact Integers' do
      largest = ((1 << 53) - 1) << 971
      Float::MAX.to_i.should == largest
      (-Float::MAX).to_int.should == -largest
      (2.0**62).to_i.should == 2**62
      (-2.0**62).to_i.should == -(2**62)
    end

    it 'reports the non-finite value when integer conversion fails' do
      -> { Float::NAN.to_i }.should raise_error(FloatDomainError, 'NaN')
      -> { Float::INFINITY.to_i }.should raise_error(FloatDomainError, 'Infinity')
      -> { (-Float::INFINITY).to_int }.should raise_error(FloatDomainError, '-Infinity')
    end
  end

  describe 'decimal rounding' do
    it 'keeps a large negative precision result exact' do
      Float::MAX.round(-308).should == 2 * 10**308
      (-1.0).floor(-324).should == -(10**324)
    end

    it 'rounds subnormal values without overflowing the decimal scale' do
      smallest = 0.0.next_float
      smallest.ceil(323).should == 1.0e-323
      smallest.round(324).should == smallest
    end

    it 'coerces precision and accepts case-insensitive half modes' do
      precision = Object.new
      def precision.to_int
        1
      end

      5.55.round(precision, half: 'DOWN').should == 5.5
      (25.1).round(-1, half: :EVEN).should == 20
      -> { 2.5.round(2**31) }.should raise_error(RangeError)
    end

    it 'reports the half-even domain error at zero precision' do
      -> { Float::INFINITY.round(half: :even) }.should raise_error(FloatDomainError, 'NaN')
    end
  end

  describe 'Float()' do
    ruby_version_is ''...'3.4' do
      it 'cannot parse 10.' do
        -> { Float('10.') }.should raise_error(ArgumentError, 'invalid value for Float(): "10."')
      end

      it 'raises an error for invalid inputs' do
        -> { Float('') }.should raise_error(ArgumentError, 'invalid value for Float(): ""')
        %w[x . 5x 0b1 10e10.5 10__10 10.10__10].each do |input|
          -> { Float(input) }.should raise_error(ArgumentError, "invalid value for Float(): #{input.inspect}")
        end
      end
    end

    ruby_version_is '3.4' do
      it 'can parse 10.' do
        Float('10.').should == 10.0
      end

      it 'raises an error for invalid inputs' do
        -> { Float('') }.should raise_error(ArgumentError, 'invalid value for Float(): ""')
        %w[x . 5x 0b1 10e10.5 10__10 10.10__10].each do |input|
          -> { Float(input) }.should raise_error(ArgumentError, "invalid value for Float(): #{input.inspect}")
        end
      end
    end

    it 'does not show the class in TypeError for singleton objects' do
      -> { Float(nil) }.should raise_error(TypeError, "can't convert nil into Float")
      -> { Float(true) }.should raise_error(TypeError, "can't convert true into Float")
      -> { Float(false) }.should raise_error(TypeError, "can't convert false into Float")
    end
  end
end
