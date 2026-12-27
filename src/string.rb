class String
  alias replace initialize_copy
  alias slice []

  def bit_get(index, lsb_first: true)
    check_bit_order(lsb_first)
    index = bit_index(index)
    byte = getbyte(index / 8)
    byte && byte[lsb_first ? index % 8 : 7 - index % 8]
  end

  def bit_set?(index, lsb_first: true)
    bit = bit_get(index, lsb_first: lsb_first)
    bit == 1 unless bit.nil?
  end

  def bit_count(
    offset = (
      whole = true
      nil
    ),
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    check_bit_order(lsb_first)
    return each_byte.sum(&:bit_count) if whole
    raise ArgumentError, 'no bit length given' if omitted && !offset.is_a?(Range)

    count = 0
    each_bit_mask(offset, length, omitted, lsb_first, false) do |index, mask|
      count += (getbyte(index) & mask).bit_count
    end
    count
  end

  def bit_set(
    offset,
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    each_bit_mask(offset, length, omitted, lsb_first, true) { |index, mask| setbyte(index, getbyte(index) | mask) }
  end

  def bit_clear(
    offset,
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    each_bit_mask(offset, length, omitted, lsb_first, true) { |index, mask| setbyte(index, getbyte(index) & ~mask) }
  end

  def bit_flip(
    offset,
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    each_bit_mask(offset, length, omitted, lsb_first, true) { |index, mask| setbyte(index, getbyte(index) ^ mask) }
  end

  private def check_bit_order(order)
    unless true.equal?(order) || false.equal?(order)
      raise ArgumentError, "expected true or false as lsb_first: #{order.inspect}"
    end
  end

  private def bit_index(index)
    index = Integer.try_convert(index) or raise TypeError, 'expected an Integer'
    raise IndexError, 'bit index out of string' if index.negative?
    index
  end

  # Visit one byte at a time. The first and last byte may be partial.
  private def each_bit_mask(offset, length, omitted, lsb_first, writing)
    check_bit_order(lsb_first)
    limit = bytesize * 8
    if offset.is_a?(Range)
      raise ArgumentError, 'bit length not allowed with a Range' unless omitted
      first = offset.begin.nil? ? 0 : bit_index(offset.begin)
      stop = offset.end.nil? ? limit : bit_index(offset.end) + (offset.exclude_end? ? 0 : 1)
    else
      first = bit_index(offset)
      length = omitted ? 1 : Integer.try_convert(length)
      raise TypeError, 'expected an Integer' unless length
      raise ArgumentError, 'negative bit length' if length.negative?
      stop = first + length
    end

    if writing
      raise IndexError, 'bit range out of string' if first > limit || stop > limit
      raise FrozenError, "can't modify frozen String" if frozen?
    end
    stop = limit if stop > limit
    while first < stop
      shift = first % 8
      width = [8 - shift, stop - first].min
      mask = ((1 << width) - 1) << (lsb_first ? shift : 8 - shift - width)
      yield first / 8, mask
      first += width
    end
    self
  end

  def bitwise_and(other) = b.bitwise_and!(other)
  def bitwise_or(other) = b.bitwise_or!(other)
  def bitwise_xor(other) = b.bitwise_xor!(other)
  def bitwise_not = b.bitwise_not!

  def bitwise_and!(other)
    bitwise_update(other) { |left, right| left & right }
  end

  def bitwise_or!(other)
    bitwise_update(other) { |left, right| left | right }
  end

  def bitwise_xor!(other)
    bitwise_update(other) { |left, right| left ^ right }
  end

  def bitwise_not!
    raise FrozenError, "can't modify frozen String" if frozen?
    bytesize.times { |i| setbyte(i, 255 ^ getbyte(i)) }
    self
  end

  private def bitwise_update(other)
    other = String.try_convert(other) or raise TypeError, 'expected a String'
    raise ArgumentError, 'byte sizes differ' unless bytesize == other.bytesize
    raise FrozenError, "can't modify frozen String" if frozen?
    bytesize.times { |i| setbyte(i, yield(getbyte(i), other.getbyte(i))) }
    self
  end

  private def translate_hash(table, inplace)
    raise ArgumentError, "invalid byte sequence in #{encoding}" unless valid_encoding?
    replacements = {}
    table.each_pair do |key, value|
      key = String.try_convert(key) or raise TypeError, 'no implicit conversion into String'
      value = String.try_convert(value) or raise TypeError, 'no implicit conversion into String'
      raise ArgumentError, 'keys must be of size 1' unless key.length == 1
      unless Encoding.compatible?(self, key) && Encoding.compatible?(self, value)
        raise Encoding::CompatibilityError, 'incompatible character encodings'
      end
      replacements[key] = value
    end

    result = String.new(encoding: encoding)
    changed = false
    each_char do |char|
      if (replacement = replacements[char])
        changed = true
        result << replacement
      else
        result << char
      end
    end
    return result unless inplace
    replace(result) if changed
  end

  def unicode_normalize(form = :nfc)
    require 'unicode_normalize/normalize'
    UnicodeNormalize.normalize(self, form)
  end

  def unicode_normalize!(form = :nfc)
    require 'unicode_normalize/normalize'
    replace(UnicodeNormalize.normalize(self, form))
  end

  def unicode_normalized?(form = :nfc)
    require 'unicode_normalize/normalize'
    UnicodeNormalize.normalized?(self, form)
  end

  def %(args)
    positional_args =
      if args.respond_to?(:to_ary)
        if (ary = args.to_ary).nil?
          [args]
        elsif ary.is_a?(Array)
          ary
        else
          raise TypeError,
                "can't convert #{args.class.name} to Array (#{args.class.name}#to_ary gives #{ary.class.name})"
        end
      else
        [args]
      end
    Kernel.sprintf(self, *positional_args)
  end
end
