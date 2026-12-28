class String
  alias replace initialize_copy
  alias slice []

  def bit_get(offset, length = (omitted = true), lsb_first: true)
    check_bit_order(lsb_first)
    return single_bit(offset, lsb_first) if omitted && !offset.is_a?(Range)

    first, stop = bit_bounds(offset, length, omitted)
    limit = bytesize * 8
    stop ||= limit
    return nil if first > limit || stop > limit

    value = 0
    each_bit_mask(first, stop, lsb_first) do |index, mask, shift, position|
      value |= ((getbyte(index) & mask) >> shift) << position
    end
    value
  end

  def bit_put(offset, length = (omitted = true), value, lsb_first: true)
    check_bit_order(lsb_first)
    first, stop = bit_bounds(offset, length, omitted)
    value = Integer.try_convert(value) or raise TypeError, 'expected an Integer'
    stop = check_bit_write(offset, first, stop, omitted)
    width = [stop - first, 0].max
    if value.negative? || value.bit_length > width
      label = value.bit_length > 62 ? 'bignum' : value
      raise RangeError, "#{label} out of #{width}-bit range"
    end

    each_bit_mask(first, stop, lsb_first) do |index, mask, shift, position|
      bits = ((value >> position) << shift) & mask
      setbyte(index, (getbyte(index) & ~mask) | bits)
    end
  end

  def bit_index(bit, offset = 0, length = (omitted = true), lsb_first: true)
    check_bit_order(lsb_first)
    bit = Integer.try_convert(bit) or raise TypeError, 'expected an Integer'
    unless bit == 0 || bit == 1
      detail = ": #{bit}" if bit.bit_length <= 62
      raise ArgumentError, "expected 0 or 1 as bit#{detail}"
    end

    if omitted && !offset.is_a?(Range)
      first = bit_offset(offset)
    else
      first, stop = bit_bounds(offset, length, omitted)
    end
    limit = bytesize * 8
    invert = bit.zero? ? 0xff : 0
    each_bit_mask(first, [stop || limit, limit].min, lsb_first) do |index, mask|
      matches = (getbyte(index) ^ invert) & mask
      next if matches.zero?

      # Isolate the lowest set bit for LSB-first, or use the highest for MSB-first.
      offset = lsb_first ? (matches & -matches).bit_length - 1 : 8 - matches.bit_length
      return index * 8 + offset
    end
    nil
  end

  def bit_set?(index, lsb_first: true)
    check_bit_order(lsb_first)
    bit = single_bit(index, lsb_first)
    bit == 1 unless bit.nil?
  end

  private def single_bit(offset, lsb_first)
    index = bit_offset(offset)
    return nil if index >= bytesize * 8
    getbyte(index / 8)[lsb_first ? index % 8 : 7 - index % 8]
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

    first, stop = bit_bounds(offset, length, omitted)
    limit = bytesize * 8
    count = 0
    each_bit_mask(first, [stop || limit, limit].min, lsb_first) do |index, mask|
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
    update_bit_region(offset, length, omitted, lsb_first) { |index, mask| setbyte(index, getbyte(index) | mask) }
  end

  def bit_clear(
    offset,
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    update_bit_region(offset, length, omitted, lsb_first) { |index, mask| setbyte(index, getbyte(index) & ~mask) }
  end

  def bit_flip(
    offset,
    length = (
      omitted = true
      nil
    ),
    lsb_first: true
  )
    update_bit_region(offset, length, omitted, lsb_first) { |index, mask| setbyte(index, getbyte(index) ^ mask) }
  end

  private def check_bit_order(order)
    unless true.equal?(order) || false.equal?(order)
      raise ArgumentError, "expected true or false as lsb_first: #{order.inspect}"
    end
  end

  # Avoid inspecting arbitrary range endpoints or printing huge integers.
  private def bit_range_error(range)
    if [range.begin, range.end].all? { |n| n.nil? || (n.is_a?(Integer) && n.bit_length <= (n.negative? ? 62 : 64)) }
      raise IndexError, "bit range #{range.inspect} out of string"
    end
    raise IndexError, 'bit range out of string'
  end

  private def bit_offset(index, range = nil)
    index = Integer.try_convert(index) or raise TypeError, 'expected an Integer'
    if index.negative?
      bit_range_error(range) if range
      detail = " #{index}" if index.bit_length <= 62
      raise IndexError, "bit offset#{detail} out of string"
    end
    raise ArgumentError, "bit #{range ? 'range' : 'offset'} out of representable range" if index.bit_length > 64
    index
  end

  # Return an exclusive end, leaving open-ended ranges unresolved until
  # all arguments have been coerced (to_int can resize the receiver).
  private def bit_bounds(offset, length, omitted)
    if offset.is_a?(Range)
      raise ArgumentError, 'bit length not allowed with a Range' unless omitted
      first = offset.begin.nil? ? 0 : bit_offset(offset.begin, offset)
      stop = bit_offset(offset.end, offset) + (offset.exclude_end? ? 0 : 1) unless offset.end.nil?
    else
      first = bit_offset(offset)
      length = omitted ? 1 : Integer.try_convert(length)
      raise TypeError, 'expected an Integer' unless length
      if length.negative?
        detail = " #{length}" if length.bit_length <= 62
        raise ArgumentError, "negative bit length#{detail}"
      end
      raise ArgumentError, 'bit length out of representable range' if length.bit_length > 64
      stop = first + length
    end
    [first, stop]
  end

  private def check_bit_write(offset, first, stop, omitted)
    raise FrozenError, "can't modify frozen String" if frozen?
    limit = bytesize * 8
    stop ||= limit
    if first > limit || stop > limit
      bit_range_error(offset) if offset.is_a?(Range)
      detail = " with length #{stop - first}" unless omitted || first > limit
      raise IndexError, "bit offset #{first}#{detail} out of string"
    end
    stop
  end

  private def update_bit_region(offset, length, omitted, lsb_first, &block)
    check_bit_order(lsb_first)
    first, stop = bit_bounds(offset, length, omitted)
    each_bit_mask(first, check_bit_write(offset, first, stop, omitted), lsb_first, &block)
  end

  # The shift locates the field within the byte. The position locates
  # those same bits within the Integer read or written by bit_get/bit_put.
  private def each_bit_mask(first, stop, lsb_first)
    cursor = first
    while cursor < stop
      offset = cursor % 8
      width = [8 - offset, stop - cursor].min
      shift = lsb_first ? offset : 8 - offset - width
      position = lsb_first ? cursor - first : stop - cursor - width
      yield cursor / 8, ((1 << width) - 1) << shift, shift, position
      cursor += width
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
