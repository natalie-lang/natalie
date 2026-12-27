class << ENV
  def [](name)
    rust_call!('nat_rust_env_get', name)
  end

  def []=(name, value)
    rust_call!('nat_rust_env_set', name, value)
  end
  alias store []=

  def assoc(name)
    name = rust_call!('nat_rust_env_name', name)
    value = rust_call!('nat_rust_env_get', name)
    value && [name, value]
  end

  def clear
    rust_call!('nat_rust_env_pairs').each { |name, _| rust_call!('nat_rust_env_delete', name) }
    self
  end

  def clone(freeze: nil)
    raise ArgumentError, "unexpected value for freeze: #{freeze.class}" unless [nil, true, false].include?(freeze)
    raise TypeError, 'Cannot clone ENV, use ENV.to_h to get a copy of ENV as a hash'
  end

  def delete(name)
    value = rust_call!('nat_rust_env_delete', name)
    return value unless value.nil?
    return yield(name) if block_given?
    nil
  end

  def delete_if(&block)
    return enum_for(:delete_if) { size } unless block
    reject!(&block)
    self
  end

  def dup
    raise TypeError, 'Cannot dup ENV, use ENV.to_h to get a copy of ENV as a hash'
  end

  def each
    return enum_for(:each) { size } unless block_given?
    to_hash.each { |name, value| yield name, value }
    self
  end
  alias each_pair each

  def each_key
    return enum_for(:each_key) { size } unless block_given?
    to_hash.each_key { |name| yield name }
    self
  end

  def each_value
    return enum_for(:each_value) { size } unless block_given?
    to_hash.each_value { |value| yield value }
    self
  end

  def empty?
    rust_call!('nat_rust_env_pairs').empty?
  end

  def except(*names)
    hash = to_hash
    names.each { |name| hash.delete(name) }
    hash
  end

  def fetch(name, *default)
    raise ArgumentError, "wrong number of arguments (given #{default.size + 1}, expected 1..2)" if default.size > 1
    raise TypeError, "no implicit conversion of #{name.nil? ? 'nil' : name.class} into String" unless name.is_a?(String)
    value = rust_call!('nat_rust_env_get', name)
    return value unless value.nil?
    if block_given?
      warn('block supersedes default value argument', uplevel: 1) unless default.empty?
      return yield(name)
    end
    return default.first unless default.empty?
    raise KeyError.new("key not found: #{name.inspect}", receiver: self, key: name)
  end

  def fetch_values(*names, &block)
    names.map { |name| fetch(rust_call!('nat_rust_env_name', name), &block) }
  end

  def has_value?(value)
    return nil unless value.respond_to?(:to_str)
    to_hash.value?(value.to_str)
  end
  alias value? has_value?

  def include?(name)
    !rust_call!('nat_rust_env_get', name).nil?
  end
  alias has_key? include?
  alias member? include?
  alias key? include?

  def inspect
    to_hash.inspect
  end

  def invert
    to_hash.invert
  end

  def keep_if(&block)
    return enum_for(:keep_if) { size } unless block
    select!(&block)
    self
  end

  def key(value)
    value = rust_call!('nat_rust_env_name', value)
    rust_call!('nat_rust_env_pairs').each { |name, candidate| return name if candidate == value }
    nil
  end

  def keys
    to_hash.keys
  end

  def size
    rust_call!('nat_rust_env_pairs').size
  end
  alias length size

  def update(*hashes)
    hashes.each do |hash|
      hash = hash.to_hash if !hash.is_a?(Hash) && hash.respond_to?(:to_hash)
      raise TypeError, "no implicit conversion of #{hash.class} into Hash" unless hash.is_a?(Hash)
      hash.each do |name, value|
        previous = self[name]
        value = yield(name, previous, value) if !previous.nil? && block_given?
        self[name] = value
      end
    end
    self
  end
  alias merge! update

  def rassoc(value)
    value = value.to_str if !value.is_a?(String) && value.respond_to?(:to_str)
    return nil unless value.is_a?(String)
    name = key(value)
    name && [name, value]
  end

  def rehash
    nil
  end

  def reject(&block)
    return enum_for(:reject) { size } unless block
    to_hash.delete_if(&block)
  end

  def reject!(&block)
    return enum_for(:reject!) { size } unless block
    hash = to_hash
    names = hash.keys
    return nil if hash.reject!(&block).nil?
    names.each { |name| rust_call!('nat_rust_env_delete', name) unless hash.key?(name) }
    self
  end

  def replace(hash)
    raise TypeError, "no implicit conversion of #{hash.class} into Hash" unless hash.is_a?(Hash)
    names = {}
    hash.each do |name, value|
      raise TypeError, "no implicit conversion of #{name.class} into String" unless name.is_a?(String)
      raise TypeError, "no implicit conversion of #{value.class} into String" unless value.is_a?(String)
      names[name.b] = true
    end
    # Keep retained keys visible to concurrent snapshots during replacement.
    keys.each { |name| rust_call!('nat_rust_env_delete', name) unless names.key?(name.b) }
    hash.each { |name, value| self[name] = value }
    self
  end

  def select(&block)
    return enum_for(:select) { size } unless block
    to_hash.keep_if(&block)
  end
  alias filter select

  def select!(&block)
    return enum_for(:select!) { size } unless block
    hash = to_hash
    names = hash.keys
    return nil if hash.select!(&block).nil?
    names.each { |name| rust_call!('nat_rust_env_delete', name) unless hash.key?(name) }
    self
  end
  alias filter! select!

  def shift
    name, value = rust_call!('nat_rust_env_pairs').first
    return nil if name.nil?
    rust_call!('nat_rust_env_delete', name)
    [name, value]
  end

  def slice(*names)
    names.each_with_object({}) do |name, result|
      value = rust_call!('nat_rust_env_get', name)
      result[name] = value unless value.nil?
    end
  end

  def to_hash
    rust_call!('nat_rust_env_pairs').each_with_object({}) do |(name, value), hash|
      if block_given?
        pair = yield(name, value)
        pair = pair.to_ary if !pair.is_a?(Array) && pair.respond_to?(:to_ary)
        raise TypeError, "wrong element type #{pair.class} (expected array)" unless pair.is_a?(Array)
        raise ArgumentError, "element has wrong array length (expected 2, was #{pair.size})" unless pair.size == 2
        name, value = pair
      end
      hash[name] = value
    end
  end
  alias to_h to_hash

  def to_s
    'ENV'
  end

  def values
    to_hash.values
  end

  def values_at(*names)
    names.map { |name| self[name] }
  end
end
