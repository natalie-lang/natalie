require 'natalie/inline'

module Math
  class DomainError < StandardError
  end

  class << self
    def acos(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' unless x.between?(-1.0, 1.0)
      __rust_call__('nat_rust_math_acos', x)
    end

    def acosh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' if x < 1.0
      __rust_call__('nat_rust_math_acosh', x)
    end

    def asin(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' unless x.between?(-1.0, 1.0)
      __rust_call__('nat_rust_math_asin', x)
    end

    def asinh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_asinh', x)
    end

    def atan2(x, y)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      begin
        y = Float(y)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      __rust_call__('nat_rust_math_atan2', x, y)
    end

    def atan(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_atan', x)
    end

    def atanh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' unless x.between?(-1.0, 1.0)
      __rust_call__('nat_rust_math_atanh', x)
    end

    def cbrt(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_cbrt', x)
    end

    def cos(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_cos', x)
    end

    def cosh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_cosh', x)
    end

    def erf(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_erf', x)
    end

    def erfc(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_erfc', x)
    end

    def exp(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_exp', x)
    end

    def expm1(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_expm1', x)
    end

    def frexp(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_frexp', x)
    end

    def gamma(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      return x if x == Float::INFINITY
      raise DomainError, 'Numerical argument is out of domain' if x == -Float::INFINITY
      if x == x.floor
        raise DomainError, 'Numerical argument is out of domain' if x < 0
        return FACT_TABLE[x.to_i - 1] if x.between?(1.0, 23.0)
      end
      __rust_call__('nat_rust_math_tgamma', x)
    end

    def hypot(x, y)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      begin
        y = Float(y)
      rescue ArgumentError
        raise TypeError, "can't convert #{y.class.name} into Float"
      end
      sqrt(x**2 + y**2)
    end

    def ldexp(fraction, exponent)
      begin
        fraction = Float(fraction)
      rescue ArgumentError
        raise TypeError, "can't convert #{fraction.class.name} into Float"
      end
      begin
        exponent = Integer(exponent)
      rescue ArgumentError
        raise TypeError, "can't convert #{exponent.class.name} into Integer"
      end
      __rust_call__('nat_rust_math_ldexp', fraction, exponent)
    end

    def lgamma(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::INFINITY, 1 if x == Float::INFINITY
      raise DomainError, 'Numerical argument is out of domain' if x == -Float::INFINITY
      return Float::INFINITY, (1.0 / x).negative? ? -1 : 1 if x.zero?
      __rust_call__('nat_rust_math_lgamma', x)
    end

    def log10(x)
      raise TypeError, "can't convert String into Float" if x.is_a?(String)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' if x < 0
      __rust_call__('nat_rust_math_log10', x)
    end

    def log1p(x)
      raise TypeError, "can't convert String into Float" if x.is_a?(String)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain - log1p' if x < 0
      __rust_call__('nat_rust_math_log1p', x)
    end

    def log2(x)
      raise TypeError, "can't convert String into Float" if x.is_a?(String)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' if x < 0
      __rust_call__('nat_rust_math_log2', x)
    end

    def log(*args)
      unless args.length.between?(1, 2)
        raise ArgumentError, "wrong number of arguments (given #{args.length}, expected 1..2)"
      end
      x, base = args
      raise TypeError, "can't convert String into Float" if x.is_a?(String)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      raise DomainError, 'Numerical argument is out of domain' if x < 0
      if args.length == 2
        raise TypeError, "can't convert String into Float" if base.is_a?(String)
        begin
          base = Float(base)
        rescue ArgumentError
          raise TypeError, "can't convert #{base.class.name} into Float"
        end
        return __rust_call__('nat_rust_math_log', x) / __rust_call__('nat_rust_math_log', base)
      end
      __rust_call__('nat_rust_math_log', x)
    end

    def sin(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_sin', x)
    end

    def sinh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_sinh', x)
    end

    def tan(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_tan', x)
    end

    def tanh(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      return Float::NAN if x.nan?
      __rust_call__('nat_rust_math_tanh', x)
    end

    def sqrt(x)
      begin
        x = Float(x)
      rescue ArgumentError
        raise TypeError, "can't convert #{x.class.name} into Float"
      end
      raise DomainError, 'Numerical argument is out of domain' if x.negative?
      __rust_call__('nat_rust_math_sqrt', x)
    end
  end

  private

  def acos(x)
    Math.acos(x)
  end

  def acosh(x)
    Math.acosh(x)
  end

  def asin(x)
    Math.asin(x)
  end

  def asinh(x)
    Math.asinh(x)
  end

  def atan2(x, y)
    Math.atan2(x, y)
  end

  def atan(x)
    Math.atan(x)
  end

  def atanh(x)
    Math.atanh(x)
  end

  def cbrt(x)
    Math.cbrt(x)
  end

  def cos(x)
    Math.cos(x)
  end

  def cosh(x)
    Math.cosh(x)
  end

  def erf(x)
    Math.erf(x)
  end

  def erfc(x)
    Math.erfc(x)
  end

  def exp(x)
    Math.exp(x)
  end

  def expm1(x)
    Math.expm1(x)
  end

  def frexp(x)
    Math.frexp(x)
  end

  def gamma(x)
    Math.gamma(x)
  end

  def hypot(x, y)
    Math.hypot(x, y)
  end

  def ldexp(fraction, exponent)
    Math.ldexp(fraction, exponent)
  end

  def lgamma(x)
    Math.lgamma(x)
  end

  def log10(x)
    Math.log10(x)
  end

  def log1p(x)
    Math.log1p(x)
  end

  def log2(x)
    Math.log2(x)
  end

  def log(x)
    Math.log(x)
  end

  def sin(x)
    Math.sin(x)
  end

  def sinh(x)
    Math.sinh(x)
  end

  def tan(x)
    Math.tan(x)
  end

  def tanh(x)
    Math.tanh(x)
  end

  def sqrt(x)
    Math.sqrt(x)
  end

  FACT_TABLE = [
    1.0,
    1.0,
    2.0,
    6.0,
    24.0,
    120.0,
    720.0,
    5040.0,
    40320.0,
    362880.0,
    3628800.0,
    39916800.0,
    479001600.0,
    6227020800.0,
    87178291200.0,
    1307674368000.0,
    20922789888000.0,
    355687428096000.0,
    6402373705728000.0,
    121645100408832000.0,
    2432902008176640000.0,
    51090942171709440000.0,
    1124000727777607680000.0,
  ]
end
