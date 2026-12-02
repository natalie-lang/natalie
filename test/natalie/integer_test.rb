require_relative '../spec_helper'

describe 'integer' do
  describe 'wide shifts' do
    it 'rounds negative right shifts when whole words or individual bits are discarded' do
      high_words = ((1 << 64) - 1) << 32
      (-high_words >> 32).should == -((1 << 64) - 1)
      (-high_words - 1 >> 32).should == -(1 << 64)
      (-(1 << 96) - 1 >> 33).should == -(1 << 63) - 1
      (-(1 << 96) >> 33).should == -(1 << 63)
      (-(1 << 96) >> 128).should == -1
    end

    it 'moves bits across word boundaries in both shift directions' do
      number = (1 << 93) + (1 << 63) + 0xff
      [31, 32, 33, 63, 64, 65].each do |distance|
        scale = 2**distance
        (number << distance).should == number * scale
        (-number >> -distance).should == -number * scale
        (-number >> distance).should == -number / scale
        (number << -distance).should == number / scale
      end
    end
  end

  describe 'bit masks' do
    it 'extends signs across words for bit operations and mask predicates' do
      bit = 1 << 96
      low_bits = bit - 1
      (~low_bits).should == -bit
      (-bit & low_bits).should == 0
      (-bit | low_bits).should == -1
      (-bit ^ low_bits).should == -1
      (-bit).allbits?(-(bit << 1)).should == true
      (-bit).allbits?(-(bit >> 1)).should == false
      low_bits.nobits?(-bit).should == true
      low_bits.anybits?(-bit).should == false
    end

    it 'coerces a private to_int once per mask test' do
      calls = []
      mask = Object.new
      mask.define_singleton_method(:to_int) do
        calls << :converted
        1 << 95
      end
      mask.singleton_class.send(:private, :to_int)
      (1 << 95).allbits?(mask).should == true
      calls.should == [:converted]
    end
  end

  describe '#chr' do
    it 'coerces encoding names and creates UTF-8 bytes including NUL' do
      name = Object.new
      name.define_singleton_method(:to_str) { 'UTF-8' }
      0.chr(name).bytes.should == [0]
      0x1f600.chr(name).bytes.should == [0xf0, 0x9f, 0x98, 0x80]
      0x1f600.chr(name).encoding.should == Encoding::UTF_8
      -> { 0xd800.chr(name) }.should raise_error(RangeError, 'invalid codepoint 0xD800 in UTF-8')
      -> { 0x80.chr(Encoding::US_ASCII) }.should raise_error(RangeError, 'invalid codepoint 0x80 in US-ASCII')
    end

    it 'keeps byte defaults independent of the default internal encoding' do
      old_internal = Encoding.default_internal
      Encoding.default_internal = Encoding::UTF_8
      0x7f.chr.encoding.should == Encoding::US_ASCII
      0x80.chr.encoding.should == Encoding::BINARY
      0x100.chr.encoding.should == Encoding::UTF_8
      Encoding.default_internal = nil
      0x80.chr('internal').encoding.should == Encoding::BINARY
      -> { 0x100.chr }.should raise_error(RangeError, '256 out of char range')
    ensure
      Encoding.default_internal = old_internal
    end
  end

  describe 'greatest common divisor and least common multiple' do
    it 'normalizes signs and handles zero without dividing by zero' do
      0.gcdlcm(0).should == [0, 0]
      0.lcm(0).should == 0
      (-(1 << 62)).gcdlcm(0).should == [1 << 62, 0]
      scale = 1 << 97
      (-15 * scale).gcdlcm(21 * scale).should == [3 * scale, 105 * scale]
      Rational(-15 * scale, 21 * scale).should eql(Rational(-5, 7))
    end

    it 'requires an Integer even when one operand is zero' do
      other = Object.new
      other.define_singleton_method(:to_int) { 1 }
      %i[gcd lcm gcdlcm].each { |method| -> { 0.send(method, other) }.should raise_error(TypeError, 'not an integer') }
    end
  end

  describe '.sqrt' do
    it 'returns the floor on both sides of an exact square' do
      [1 << 30, 1 << 31, (1 << 101) + 21].each do |root|
        square = root * root
        Integer.sqrt(square - 1).should == root - 1
        Integer.sqrt(square).should == root
        Integer.sqrt(square + 1).should == root
      end
    end
  end

  describe '#[]' do
    it 'indexes signed bignums without losing the borrow through zero words' do
      number = -(1 << 96)
      number[95].should == 0
      number[96].should == 1
      number[97].should == 1
      number[1 << 90].should == 1
      number[-(1 << 90)].should == 0
      (-number)[1 << 90].should == 0
    end

    it 'masks wide slices and pads negative offsets with zeros' do
      (-1)[60, 66].should == (1 << 66) - 1
      (-1)[-33, 65].should == ((1 << 32) - 1) << 33
      (1 << 70)[-64, 63].should == 0
      (1 << 70)[0, 4096].should == 1 << 70
      (-1)[1 << 90, 5].should == 31
      (-1)[3, -(1 << 90)].should == -1
      -> { (1 << 70)[1 << 90, 5] }.should raise_error(RangeError, "bignum too big to convert into 'long long'")
      -> { (1 << 70)[3, -(1 << 90)] }.should raise_error(RangeError, "bignum too big to convert into 'long long'")
    end

    it 'honors exclusive, beginless, and reversed ranges' do
      15[1...3].should == 3
      15[1...1].should == 0
      15[2...1].should == 3
      15[1.9...2.05].should == 0
      (-(1 << 96))[...96].should == 0
      -> { (-(1 << 96))[..96] }.should raise_error(ArgumentError)
      (1 << 96)[..-1].should == 0
      far = 1 << 90
      (-(1 << 96))[far..far].should == 1
      (-(1 << 96))[far...far].should == 0
    end
  end

  describe '#to_f' do
    it 'rounds halfway to even and accounts for bits below the midpoint' do
      [53, 61, 62, 63, 86, 127, 200].each do |exponent|
        base = 1 << exponent
        ulp = 1 << (exponent - 52)
        midpoint = base + ulp / 2
        first = base.to_f
        second = first.next_float
        (midpoint - 1).to_f.should eql(first)
        midpoint.to_f.should eql(first)
        (midpoint + 1).to_f.should eql(second)
        (midpoint + ulp).to_f.should eql(second.next_float)
        (-midpoint - 1).to_f.should eql(-second)
      end
    end

    it 'keeps values finite up to the binary64 overflow midpoint' do
      maximum = (1 << 1024) - (1 << 971)
      midpoint = maximum + (1 << 970)
      (maximum + 1).to_f.should eql(Float::MAX)
      (midpoint - 1).to_f.should eql(Float::MAX)
      (1 - midpoint).to_f.should eql(-Float::MAX)
      midpoint.to_f.should eql(Float::INFINITY)
      (-midpoint).to_f.should eql(-Float::INFINITY)
      (1 << 2048).to_f.should eql(Float::INFINITY)
      ((maximum + 1) + 0.0).should eql(Float::MAX)
      (0.0 + (maximum + 1)).should eql(Float::MAX)
      [maximum + 1].pack('G').unpack1('G').should eql(Float::MAX)
    end
  end

  describe 'decimal rounding' do
    it 'preserves bignum results for directed rounding' do
      scale = 10**75
      (scale + 1).floor(-75).should eql(scale)
      (scale + 1).ceil(-75).should eql(2 * scale)
      (-scale - 1).floor(-75).should eql(-2 * scale)
      (-scale - 1).truncate(-75).should eql(-scale)
      (-(1 << 62) + 1).floor(-1).should eql(-4_611_686_018_427_387_910)
      ((1 << 62) - 1).ceil(-1).should eql(4_611_686_018_427_387_910)
    end

    it 'rounds negative values away from zero when appropriate' do
      (-16).round(-1).should == -20
      (-14).round(-1).should == -10
      scale = 10**75
      half = scale / 2
      (-scale - half).round(-75, half: :even).should == -2 * scale
      (-2 * scale - half).round(-75, half: :even).should == -2 * scale
      (-scale - half).round(-75, half: :up).should == -2 * scale
      (-scale - half).round(-75, half: :down).should == -scale
    end

    it 'coerces the precision and avoids constructing a scale for a zero result' do
      precision = Object.new
      precision.define_singleton_method(:to_int) { -1 }
      123.floor(precision).should == 120
      123.ceil(-1.9).should == 130
      123.round(-(1 << 31)).should == 0
      (-123).truncate(-(1 << 31)).should == 0
      -> { 123.floor(1 << 31) }.should raise_error(RangeError, "integer 2147483648 too big to convert to 'int'")
    end
  end

  describe 'exponentiation' do
    it 'retains exact powers across the fixnum boundaries' do
      ((-2)**61).should eql(-(1 << 61))
      ((-2)**63).should eql(-(1 << 63))
      (2**62).should eql(1 << 62)
      ((-1)**-(1 << 100)).should eql(1)
      ((-1)**-((1 << 100) + 1)).should eql(-1)
      (1**-(1 << 100)).should eql(1)
    end

    it 'normalizes negative Integer powers and selects the mixed result type' do
      reciprocal = (-2)**-3
      reciprocal.should eql(Rational(-1, 8))
      reciprocal.denominator.should == 8
      ((-4)**2.0).should eql(16.0)
      ((-4)**0.5).should eql(Complex(0.0, 2.0))
      ((-4)**Rational(2, 1)).should eql(Rational(16, 1))
      -> { 0**-2 }.should raise_error(ZeroDivisionError)
      -> { 2**-(1 << 100) }.should raise_error(ArgumentError, 'exponent is too large')
    end

    it 'reduces intermediate powers with bignum exponents and either modulus sign' do
      exponent = (1 << 180) + 123
      base = -((1 << 129) + 3)
      modulus = (1 << 97) + 19
      7.pow(exponent, 101).should == 29
      base.pow(exponent, modulus).should == 13_228_629_847_680_472_510_633_440_130
      base.pow(exponent, -modulus).should == -145_227_695_180_848_202_676_454_460_561
      2.pow(0, -7).should == -6
      2.pow(0, -1).should == 0
    end

    it 'validates modular arguments before any coercion or exponentiation' do
      exponent = Object.new
      exponent.define_singleton_method(:coerce) { |_base| raise 'unexpected coercion' }
      -> { 2.pow(exponent, 3) }.should raise_error(TypeError)
      -> { 2.pow(-2, nil) }.should raise_error(RangeError)
      -> { 2.pow(1 << 180, 0) }.should raise_error(ZeroDivisionError)
      -> { 0.pow(0, 0) }.should raise_error(ZeroDivisionError)
      0.pow(1 << 180, 0).should == 0
    end
  end

  describe 'comparison' do
    it 'orders integers and floats exactly across both precision boundaries' do
      [1 << 53, 1 << 62, 1 << 100].each do |whole|
        rounded = whole.to_f
        ((whole + 1) <=> rounded).should == 1
        ((whole + 1) == rounded).should == false
        ((whole - 1) < rounded).should == true
        ((whole + 1) > rounded).should == true
        ((-whole - 1) <= -rounded).should == true
        ((-whole + 1) >= -rounded).should == true
        (whole === rounded).should == true
        ((whole + 1) <=> Float::INFINITY).should == -1
        (whole <=> Float::NAN).should == nil
        (whole <= Float::NAN).should == false
      end
    end

    it 'compares both coerced operands and preserves the delegated result' do
      other = Object.new
      other.define_singleton_method(:coerce) { |_integer| [8, 7] }
      (1 <=> other).should == 1
      (1 > other).should == true

      left = Object.new
      left.define_singleton_method(:<) { |right| right }
      other.define_singleton_method(:coerce) { |_integer| [left, :coerced] }
      (1 < other).should == :coerced
    end

    it 'distinguishes a declined ordering from an invalid coercion and reverses equality' do
      other = Object.new
      other.define_singleton_method(:coerce) { |_integer| nil }
      (1 <=> other).should == nil
      -> { 1 >= other }.should raise_error(ArgumentError)

      other.define_singleton_method(:coerce) { |_integer| [1] }
      -> { 1 <=> other }.should raise_error(TypeError, 'coerce must return [x, y]')
      other.define_singleton_method(:==) { |integer| integer if integer == 1 }
      (1 == other).should == true
      (2 === other).should == false
    end

    it 'propagates a throw from coercion or delegated comparison' do
      other = Object.new
      other.define_singleton_method(:coerce) { |_integer| throw :coerce, 7 }
      catch(:coerce) { 1 <=> other }.should == 7

      left = Object.new
      left.define_singleton_method(:>=) { |right| throw :compare, right }
      other.define_singleton_method(:coerce) { |_integer| [left, 8] }
      catch(:compare) { 1 >= other }.should == 8
    end
  end

  describe 'iteration' do
    it 'crosses both fixnum boundaries without losing a value' do
      high = (1 << 62) - 1
      low = -(1 << 62)
      high.upto(high + 2).to_a.should == [high, high + 1, high + 2]
      low.downto(low - 2).to_a.should == [low, low - 1, low - 2]
      low.upto(high).size.should == 1 << 63
    end

    it 'retains the endpoint for lazy sizing and returns the receiver on completion' do
      first = 1 << 80
      iterator = first.upto(first + 2)
      GC.start
      iterator.size.should == 3
      iterator.to_a.should == [first, first + 1, first + 2]
      first.upto(first) {}.should == first
      1.downto(2) {}.should == 1
    end

    it 'sizes non-integral endpoints and defers invalid endpoint errors' do
      1.upto(2.9).size.should == 2
      1.downto(Rational(-5, 2)).size.should == 4
      (-(1 << 62)).upto(Rational(7, 2)).size.should == (1 << 62) + 4
      1.upto(Float::INFINITY).size.should == Float::INFINITY
      invalid = 1.upto('x')
      -> { invalid.size }.should raise_error(ArgumentError)
    end

    it 'preserves block exits across bignum iteration' do
      events = []
      high = 1 << 62
      result =
        high.upto(high + 5) do |value|
          GC.start
          break value if value == high + 1
        ensure
          events << value
        end
      result.should == high + 1
      events.should == [high, high + 1]
      (1 << 80).times { |value| break value if value == 1 }.should == 1
    end
  end

  describe '#succ' do
    it 'returns the next successive integer' do
      -1.succ.should == 0
      1.succ.should == 2
      100.succ.should == 101
    end
  end

  describe 'basic arithmetic' do
    it 'promotes results exactly at the fixnum boundaries' do
      low = -(1 << 62)
      high = (1 << 62) - 1
      (high + 1).should == high.next
      (low - 1).should == low.pred
      (-low).should == 1 << 62
      low.magnitude.should == 1 << 62
      (low * high).should == -(1 << 124) + (1 << 62)
    end

    it 'uses both operands returned by private coerce' do
      operand = Object.new
      class << operand
        private def coerce(number)
          raise unless number == 8
          GC.start
          [7, 3]
        end
      end

      (8 + operand).should == 10
      (8 - operand).should == 4
      (8 * operand).should == 21
    end

    it 'handles an Integer and a Float returned by coerce' do
      operand = Object.new
      def operand.coerce(_)
        [7, 3.5]
      end

      (8 + operand).should eql(10.5)
      (8 - operand).should eql(3.5)
      (8 * operand).should eql(24.5)
    end
  end

  describe 'bitwise operations' do
    it 'uses both replacement operands from coerce' do
      operand = Object.new
      def operand.coerce(number)
        raise unless number == 8
        GC.start
        [7, 3]
      end

      (8 & operand).should == 3
      (8 | operand).should == 7
      (8 ^ operand).should == 4
    end

    it 'coerces shift counts even when the receiver is zero' do
      seen = []
      count = Object.new
      count.define_singleton_method(:to_int) do
        seen << :converted
        1 << 80
      end

      (0 << count).should == 0
      (-5 >> count).should == -1
      seen.should == %i[converted converted]
      -> { 0 << nil }.should raise_error(TypeError)
    end

    it 'measures signed bit lengths and unsigned storage sizes exactly' do
      (1 << 61).bit_length.should == 62
      (-(1 << 80)).bit_length.should == 80
      (-(1 << 80) - 1).bit_length.should == 81
      (-(1 << 80) + 1).size.should == 10
    end

    it 'XORs the extra words of a wider bignum with zero' do
      wide = (1 << 100) + (1 << 65) + 3
      (0 ^ wide).should == wide
      (wide ^ 1).should == wide - 1
      ((-wide) ^ -wide).should == 0
      (-1 ^ (-(1 << 63) - 1)).should == 1 << 63
    end
  end

  describe 'modulo' do
    it 'returns the modulo result' do
      (6 % 2).should == 0
      (6 % 3).should == 0
      (6 % 4).should == 2
      (6 % 5).should == 1
      (-2 % 10).should == 8
    end

    it 'handles bignums correctly' do
      bignum = bignum_value
      (bignum % -50).should == -34
      (bignum % -500).should == -384
      (bignum % -999).should == -839
      (bignum % -1009).should == -625
      (-bignum % 999).should == 839
      (-bignum % -999).should == -160
      (-2 % bignum).should == bignum - 2
    end

    it 'handles modulo with float as argument correctly' do
      (6 % 3.5).should == 2.5
      (6 % -3.5).should == -1.0
      (6 % 7.5).should == 6.0
      (6 % 1.5).should == 0.0
      (bignum_value % 4.5).should == 2.5
      (bignum_value % -4.5).should == -2.0
    end

    it 'handles modulo with rational as argument correctly' do
      (5 % Rational(3, 1)).should == Rational(2, 1)
      (5 % Rational(3, 2)).should == Rational(1, 2)
    end
  end

  describe '** (exponentiation)' do
    it 'raises the number to the given power' do
      (2**2).should == 4
      (2**3).should == 8
      (2**4).should == 16
    end
  end

  describe '*' do
    it 'works for integers' do
      (2 * 3).should == 6
    end

    it 'works for floats' do
      (2 * 2.5).should == 5.0
    end

    it 'detect overflows correctly' do
      (fixnum_max * fixnum_max).should > fixnum_max
      (fixnum_max * -fixnum_max).should < -fixnum_max
      (-fixnum_max * fixnum_max).should < -fixnum_max
      (-fixnum_max * -fixnum_max).should > fixnum_max
    end
  end

  describe '+' do
    it 'works for integers' do
      (2 + 3).should == 5
    end

    it 'works for floats' do
      (2 + 2.5).should == 4.5
    end

    it 'detect overflows correctly' do
      (fixnum_max + 2).should > fixnum_max
      (2 + fixnum_max).should > fixnum_max
      (-fixnum_max + -2).should < -fixnum_max
      (-2 + -fixnum_max).should < -fixnum_max
    end

    it 'works with type coercion that returns ints' do
      obj = mock('type coercion')
      obj.should_receive(:coerce).with(2).and_return([2, 3])
      (2 + obj).should == 5
    end

    it 'works with type coercion that returns other datatypes' do
      (2 + Complex(3)).should == Complex(5)
      (2 + Complex(3, 1)).should == Complex(5, 1)
    end

    it 'raises for arguments that do not support coercion' do
      -> { 1 + 'string' }.should raise_error(TypeError)
    end
  end

  describe '-' do
    it 'works for integers' do
      (3 - 2).should == 1
      (2 - 3).should == -1
    end

    it 'works for floats' do
      (2 - 1.0).should == 1.0
      (2 - 2.5).should == -0.5
    end

    it 'detect overflows correctly' do
      (fixnum_max - -2).should > fixnum_max
      (2 - -fixnum_max).should > fixnum_max
      (-2 - fixnum_max).should < -fixnum_max
      (-fixnum_max - 2).should < -fixnum_max
    end

    it 'works with type coercion that returns ints' do
      obj = mock('type coercion')
      obj.should_receive(:coerce).with(5).and_return([5, 3])
      (5 - obj).should == 2
    end

    it 'works with type coercion that returns other datatypes' do
      (5 - Complex(3)).should == Complex(2)
      (5 - Complex(3, 1)).should == Complex(2, -1)
    end

    it 'raises for arguments that do not support coercion' do
      -> { 1 - 'string' }.should raise_error(TypeError)
    end
  end

  describe '/' do
    it 'works for whole quotients' do
      (6 / 2).should == 3
    end

    it 'works for floats' do
      (7 / 2.0).should == 3.5
    end

    it 'returns quotient of integer division rounded down' do
      (3 / 2).should == 1
      (11 / 6).should == 1
    end

    it 'raises ZeroDivisionError when dividing by zero' do
      -> { 2 / 0 }.should raise_error(ZeroDivisionError)
    end
  end

  describe '#fdiv' do
    it 'rounds an Integer quotient without converting the operands to Float' do
      ((1 << 53) + 1).fdiv(3).should == 3_002_399_751_580_331.0
      (1 << 2000).fdiv(1 << 1999).should == 2.0
      ((1 << 1024) - (1 << 971)).fdiv(1).should == Float::MAX
    end

    it 'rounds subnormal quotients and preserves the sign of underflow' do
      1.fdiv(1 << 1075).should == 0.0
      3.fdiv(1 << 1076).should == 0.0.next_float
      (1.0 / (-1).fdiv(1 << 1075)).should == -Float::INFINITY
    end

    it 'scales a Float divisor when the Integer cannot be converted to a finite Float' do
      (1 << 1075).fdiv(2.0**1023).should == 2.0**52
    end

    it 'returns a Float from the result of the coerced receiver’s fdiv' do
      receiver = Object.new
      receiver.define_singleton_method(:fdiv) { |divisor| divisor + 2 }
      operand = Object.new
      operand.define_singleton_method(:coerce) { |value| [receiver, value] }
      3.fdiv(operand).should eql(5.0)
    end
  end

  describe '#divmod' do
    it 'preserves the floor quotient and divisor-signed remainder through promotion' do
      boundary = 1 << 62
      (-boundary).divmod(-1).should == [boundary, 0]
      (-boundary / -1).should == boundary
      (boundary % -3).should == -2
      boundary.divmod(-3).should == [-1_537_228_672_809_129_302, -2]

      divisor = 1 << 100
      (-divisor - 1).divmod(divisor).should == [-2, divisor - 1]
      (divisor + 1).divmod(-divisor).should == [-2, 1 - divisor]
      (-divisor - 1).divmod(-divisor).should == [1, -1]
    end

    it 'recovers the quotient from the Float remainder when division rounds up' do
      quotient, remainder = 1.divmod(0.1)
      quotient.should == 9
      remainder.should eql(1 % 0.1)
      -> { 1.divmod(-0.0) }.should raise_error(ZeroDivisionError)
      -> { 1.divmod(Float::NAN) }.should raise_error(FloatDomainError)
    end

    it 'uses both replacement operands and calls coerce once for the quotient and remainder' do
      calls = []
      other = Object.new
      other.define_singleton_method(:coerce) do |integer|
        calls << integer
        [7, 2.0]
      end
      1.divmod(other).should == [3, 1.0]
      calls.should == [1]
      (1 / other).should eql(3.5)
      (1 % other).should eql(1.0)

      left = Object.new
      left.define_singleton_method(:divmod) { |right| throw :division, right }
      other.define_singleton_method(:coerce) { |_integer| [left, :delegated] }
      catch(:division) { 1.divmod(other) }.should == :delegated
    end
  end

  describe '==' do
    it 'works for integers' do
      (2 == 2).should == true
      (2 == 3).should == false
    end

    it 'works for rationals' do
      (0 == Rational(1, 2)).should == false
      (1 == Rational(1, 2)).should == false
      (1 == Rational(1, 1)).should == true
    end

    it 'handles bignums correctly' do
      (1 == bignum_value).should == false
      (0 == bignum_value).should == false
      (-1 == bignum_value).should == false

      (bignum_value == 1).should == false
      (bignum_value == 0).should == false
      (bignum_value == -1).should == false

      (bignum_value == bignum_value).should == true
      (-bignum_value == -bignum_value).should == true
      (-bignum_value == bignum_value - 1).should == false
    end
  end

  describe 'eql?' do
    it 'compares integers for equality' do
      (2.eql?(2)).should == true
      (2.eql?(3)).should == false
    end
  end

  describe '<=>' do
    it 'works for rationals' do
      (0 <=> Rational(1, 2)).should == -1
      (1 <=> Rational(1, 2)).should == 1
      (1 <=> Rational(1, 1)).should == 0
    end
  end

  describe '<' do
    it 'returns true if we are less than the given integer' do
      (1 < 10).should == true
    end

    it 'returns false if we are more than or equal to the given integer' do
      (1 < 1).should == false
      (11 < 10).should == false
      (2 < 1).should == false
    end

    it 'works for rationals' do
      (0 < Rational(1, 2)).should == true
      (1 < Rational(1, 2)).should == false
      (1 < Rational(1, 1)).should == false
    end

    it 'handles bignums correctly' do
      (1 < bignum_value).should == true
      (0 < bignum_value).should == true
      (-1 < bignum_value).should == true

      (1 < -bignum_value).should == false
      (0 < -bignum_value).should == false
      (-1 < -bignum_value).should == false

      (bignum_value < 1).should == false
      (bignum_value < 0).should == false
      (bignum_value < -1).should == false

      (-bignum_value < 1).should == true
      (-bignum_value < 0).should == true
      (-bignum_value < -1).should == true

      (-bignum_value < bignum_value).should == true
      (bignum_value < -bignum_value).should == false
      (bignum_value < bignum_value - 1).should == false
      (bignum_value - 1 < bignum_value).should == true
    end
  end

  describe '<=' do
    it 'returns true if we are less than or equal to the given integer' do
      (1 <= 10).should == true
      (1 <= 1).should == true
    end

    it 'returns false if we are more than the given integer' do
      (11 <= 10).should == false
      (2 <= 1).should == false
    end

    it 'works for rationals' do
      (0 <= Rational(1, 2)).should == true
      (1 <= Rational(1, 2)).should == false
      (1 <= Rational(1, 1)).should == true
    end
  end

  describe '>' do
    it 'returns true if we are greater than the given integer' do
      (10 > 1).should == true
    end

    it 'returns false if we are less than or equal to the given integer' do
      (1 > 1).should == false
      (10 > 11).should == false
      (1 > 2).should == false
    end

    it 'works for rationals' do
      (0 > Rational(1, 2)).should == false
      (1 > Rational(1, 2)).should == true
      (1 > Rational(1, 1)).should == false
    end
  end

  describe '>=' do
    it 'returns true if we are greater than or equal to the given integer' do
      (10 >= 1).should == true
      (1 >= 1).should == true
    end

    it 'returns false if we are less than the given integer' do
      (10 >= 11).should == false
      (1 >= 2).should == false
    end

    it 'works for rationals' do
      (0 >= Rational(1, 2)).should == false
      (1 >= Rational(1, 2)).should == true
      (1 >= Rational(1, 1)).should == true
    end
  end

  describe '#odd?' do
    it 'returns whether the integer is odd' do
      -2.odd?.should == false
      -1.odd?.should == true
      0.odd?.should == false
      1.odd?.should == true
      2.odd?.should == false
    end
  end

  describe '#even?' do
    it 'returns whether the integer is even' do
      -2.even?.should == true
      -1.even?.should == false
      0.even?.should == true
      1.even?.should == false
      2.even?.should == true
    end
  end

  describe '#zero?' do
    it 'returns whether the integer is zero' do
      0.zero?.should == true
      1.zero?.should == false
      -1.zero?.should == false
    end
  end

  describe '#&' do
    it 'can coerce into two other objects' do
      obj1 = mock('fixnum bit and lhs')
      obj2 = mock('fixnum bit and rhs')
      obj1.should_receive(:coerce).with(6).and_return([obj2, obj1])
      obj2.should_receive(:&).with(obj1).and_return(:pass)
      (6 & obj1).should == :pass
    end
  end

  describe '#|' do
    it 'can coerce into two other objects' do
      obj1 = mock('fixnum bit and lhs')
      obj2 = mock('fixnum bit and rhs')
      obj1.should_receive(:coerce).with(6).and_return([obj2, obj1])
      obj2.should_receive(:|).with(obj1).and_return(:pass)
      (6 | obj1).should == :pass
    end
  end

  describe '#^' do
    it 'can coerce into two other objects' do
      obj1 = mock('fixnum bit and lhs')
      obj2 = mock('fixnum bit and rhs')
      obj1.should_receive(:coerce).with(6).and_return([obj2, obj1])
      obj2.should_receive(:^).with(obj1).and_return(:pass)
      (6 ^ obj1).should == :pass
    end
  end

  describe '#round' do
    it 'returns zero if 10^-ndigits > NAT_MAX_FIXNUM' do
      fixnum_max.round(-71).should == 0
    end

    it 'works with bigints' do
      (25 * 10**70).round(-71, half: :up).should eql(30 * 10**70)
      (25 * 10**70).round(-71, half: :down).should eql(20 * 10**70)
      (25 * 10**70).round(-71, half: :even).should eql(20 * 10**70)
      (25 * 10**70).round(-71, half: nil).should eql(30 * 10**70)
      (35 * 10**70).round(-71, half: :up).should eql(40 * 10**70)
      (35 * 10**70).round(-71, half: :down).should eql(30 * 10**70)
      (35 * 10**70).round(-71, half: :even).should eql(40 * 10**70)
      (35 * 10**70).round(-71, half: nil).should eql(40 * 10**70)

      (-25 * 10**70).round(-71, half: :up).should eql(-30 * 10**70)
      (-25 * 10**70).round(-71, half: :down).should eql(-20 * 10**70)
      (-25 * 10**70).round(-71, half: :even).should eql(-20 * 10**70)
      (-25 * 10**70).round(-71, half: nil).should eql(-30 * 10**70)
    end
  end

  describe '#times' do
    it 'handles bignums correctly' do
      bignum_value.times.size.should == bignum_value

      # We just test if the loop "starts" (iterating until we reach bignum sizes would take ages)
      i = 0
      bignum_value.times do |n|
        i += 1
        break if i == 5
      end
      i.should == 5

      (-bignum_value).times.size.should == 0
      i = (-bignum_value).times {}
      i.should == -bignum_value
    end
  end

  describe '#to_s' do
    it 'returns a base-10 string representation' do
      -10.to_s.should == '-10'
      0.to_s.should == '0'
      1981.to_s.should == '1981'
    end

    it 'given a base, returns a string representation of that base' do
      0.to_s(16).should == '0'
      1981.to_s(16).should == '7bd'
      -1981.to_s(16).should == '-7bd'
    end

    it 'validates and coerces the radix even for zero' do
      calls = []
      radix = Object.new
      radix.define_singleton_method(:to_int) do
        calls << :to_int
        16
      end
      0.to_s(radix).should == '0'
      calls.should == [:to_int]
      0.to_s.encoding.should == Encoding::US_ASCII
      0.inspect.encoding.should == Encoding::US_ASCII
      -> { 0.to_s(1) }.should raise_error(ArgumentError, 'invalid radix 1')
      -> { 0.to_s(1 << 31) }.should raise_error(RangeError, "integer 2147483648 too big to convert to 'int'")
    end

    it 'keeps zero digits between bignum limbs and between radix chunks' do
      ((1 << 127) + 1).to_s(32).should == '4' + '0' * 24 + '1'
      (-((1 << 96) + 7)).to_s(8).should == '-1' + '0' * 31 + '7'
      ((36**30) + 35).to_s(36).should == '1' + '0' * 29 + 'z'
      (-(10**36) - 1).inspect.should == '-1' + '0' * 35 + '1'
      (-(1 << 62)).to_s(2).should == '-1' + '0' * 62
    end
  end

  describe '#truncate' do
    it 'works with bignums' do
      (21 * 10**70).truncate(-71).should eql(20 * 10**70)
      (28 * 10**70).truncate(-71).should eql(20 * 10**70)
      (-21 * 10**70).truncate(-71).should eql(-20 * 10**70)
      (-28 * 10**70).truncate(-71).should eql(-20 * 10**70)
    end
  end

  describe '#send' do
    def foo(*args, **kwargs)
      10.times(*args, **kwargs) { |i| i }
    end

    it 'pops empty keyword hash argument' do
      -> { foo }.should_not raise_error
    end
  end
end
