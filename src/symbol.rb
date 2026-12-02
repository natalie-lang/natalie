class Symbol
  def succ = to_s.succ.to_sym
  alias next succ

  def upcase(*options) = to_s.upcase(*options).to_sym
  def downcase(*options) = to_s.downcase(*options).to_sym
  def swapcase(*options) = to_s.swapcase(*options).to_sym
  def capitalize(*options) = to_s.capitalize(*options).to_sym

  def casecmp(other)
    to_s.casecmp(other.to_s) if other.is_a?(Symbol)
  end

  def casecmp?(other)
    to_s.casecmp?(other.to_s) if other.is_a?(Symbol)
  end

  def end_with?(*suffixes) = to_s.end_with?(*suffixes)
  def length = to_s.length
  alias size length
end
