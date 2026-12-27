class String
  alias replace initialize_copy
  alias slice []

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
