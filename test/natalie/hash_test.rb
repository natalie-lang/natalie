require_relative '../spec_helper'

describe 'hash' do
  it 'iterates keys and values without dispatching to an overridden each' do
    hash =
      Class
        .new(Hash) do
          def each
            raise 'must use Hash storage'
          end
        end
        .new
    hash[:key] = :value

    hash.each_key.to_a.should == [:key]
    hash.each_value.to_a.should == [:value]
    hash.each_value.size.should == 1
  end

  it 'mixes repeated values with their keys before combining entries' do
    with_hash = ->(code) { Object.new.tap { |object| object.define_singleton_method(:hash) { code } } }
    first_key = with_hash.call(3)
    second_key = with_hash.call(5)
    first_value = with_hash.call(2)
    second_value = with_hash.call(7)
    original = { first_key => first_value, second_key => first_value }
    reordered = { second_key => first_value, first_key => first_value }
    changed = { first_key => second_value, second_key => second_value }

    original.hash.should == reordered.hash
    original.hash.should_not == changed.hash
  end

  it 'does not panic if a literal value raises an exception' do
    -> { h = { key: Hash::FOO } }.should raise_error(NameError)
  end

  it 'keeps concurrent inserts and replacements reachable through lookup and iteration' do
    hash = {}
    writers =
      4.times.map do |worker|
        Thread.new do
          64.times do |i|
            key = worker * 64 + i
            hash[key] = nil
            hash[key] = [key]
          end
        end
      end
    writers.each(&:value)
    GC.start
    hash.keys.sort.should == (0...256).to_a
    hash.all? { |key, value| hash[key] == value }.should == true
    hash.values.map(&:first).sort.should == (0...256).to_a
  end

  it 'keeps entries and order when a small hash grows' do
    names = 9.times.map { |index| :"key_#{index}" }
    hash = { :discard => nil, names[0] => String.new('key_0') }
    hash.compact!
    hash[names[1]] = String.new('key_1')
    GC.start
    hash[names[0]].should == 'key_0'
    hash[names[1]].should == 'key_1'
    names[2...8].each { |name| hash[name] = String.new(name.to_s) }
    copy = hash.dup
    GC.start
    hash[names[0]].should == 'key_0'
    hash[names[7]].should == 'key_7'
    hash[names[8]] = String.new('key_8')
    GC.start
    hash.keys.should == names
    copy.keys.should == names.take(8)
    hash.delete(names[1]).should == 'key_1'
    hash[names[1]] = 'replacement'
    hash.keys.should == names.reject { |name| name == names[1] } + [names[1]]
    copy[names[1]].should == 'key_1'
  end

  it 'reads the current pair array after a key hash callback replaces it' do
    key = Object.new
    rows = [[key, 1], [:old, 2]]
    key.define_singleton_method(:hash) do
      rows.replace([[key, 1], [:new, 3], [:nil_value]])
      GC.start
      42
    end

    hash = Hash[rows]
    hash.keys.should == [key, :new, :nil_value]
    hash.values.should == [1, 3, nil]
  end

  describe 'literal syntax' do
    it 'builds an empty hash' do
      h = {}
      h.should be_an_instance_of(Hash)
      h.empty?.should == true
    end

    it 'accepts keys and values' do
      h = { foo: 1, bar: 2 }
      h[:foo].should == 1
      h[:bar].should == 2
    end

    it 'accepts hash key shorthand' do
      foo = 1
      bar = 2
      h = { foo:, bar: }
      h[:foo].should == 1
      h[:bar].should == 2
    end
  end

  describe '.new' do
    it 'builds an empty hash' do
      Hash.new.should == {}
    end

    it 'builds a hash with a default value' do
      h = Hash.new(:bar)
      h[:foo].should == :bar
      h[:foo] = :baz
      h[:foo].should == :baz
    end

    it 'builds a hash with a default value block' do
      h = Hash.new { :buz }
      h[:foo].should == :buz
      h[:foo] = :baz
      h[:foo].should == :baz
    end

    it 'can persist default value via block' do
      h = Hash.new { |hash, key| hash[key] = 'rocks' }
      h.should == {}
      h[:foo].should == 'rocks'
      h.should == { foo: 'rocks' }
    end

    it 'does not duplicate the default value before returning' do
      default = { 1 => 2 }
      h = Hash.new(default)
      h[:foo].should == { 1 => 2 }
      h[:foo][3] = 4
      h[:foo].should == { 1 => 2, 3 => 4 }
    end

    it 'has an optional capacity keyword' do
      Hash.new(capacity: 0).should be_kind_of(Hash)
      Hash.new(capacity: -1).should be_kind_of(Hash)
      Hash.new(capacity: 3.14).should be_kind_of(Hash)
      -> { Hash.new(capacity: nil) }.should raise_error(TypeError, 'no implicit conversion from nil to integer')
      -> { Hash.new(capacity: 2**64) }.should raise_error(RangeError, /bignum too big to convert/)

      to_int = mock('to_int')
      to_int.should_receive(:to_int).and_return(10)
      Hash.new(capacity: to_int).should be_kind_of(Hash)
    end
  end

  describe '.[]' do
    it 'returns an empty hash if given no args' do
      Hash[].should == {}
    end

    it 'returns a new hash if given sequential pairs' do
      h = Hash[1, 2, 3, 4]
      h.should == { 1 => 2, 3 => 4 }
    end

    it 'returns a hash if given an array of pairs' do
      h = Hash[[['a', 100], ['b', 200], ['c']]]
      h.should == { 'a' => 100, 'b' => 200, 'c' => nil }
    end

    it 'raises an error if given an array of pairs where a pair has the wrong number of items' do
      -> { Hash[[[]]] }.should raise_error(ArgumentError, 'invalid number of elements (0 for 1..2)')
      -> { Hash[[[1, 2, 3]]] }.should raise_error(ArgumentError, 'invalid number of elements (3 for 1..2)')
    end

    it 'raises an error if given an odd number of arguments' do
      -> { Hash[1] }.should raise_error(ArgumentError, 'odd number of arguments for Hash')
    end

    it 'returns the hash if given a hash' do
      h = Hash['a' => 100, 'b' => 200]
      h.should == { 'a' => 100, 'b' => 200 }
    end

    it 'removes the default' do
      hash = Hash.new(1)
      Hash[hash].default.should be_nil
    end
  end

  describe '#dup' do
    it 'retains the default proc' do
      pr = proc { |h, k| h[k] = [] }
      hash = Hash.new(&pr)
      hash.default_proc.should == pr
      hash.dup.default_proc.should == pr
    end

    it 'retains the default value' do
      hash = Hash.new(1)
      hash.default.should == 1
      hash.dup.default.should == 1
    end
  end

  describe '#sort' do
    it 'returns a sorted array of pairs' do
      h = { 2 => 3, 1 => 2 }
      h.sort.should == [[1, 2], [2, 3]]
    end
  end

  it 'can use any object as a key' do
    { 1 => 'val' }[1].should == 'val'
    { sym: 'val' }[:sym].should == 'val'
    { 'str' => 'val' }['str'].should == 'val'
    key = Object.new
    { key => 'val' }[key].should == 'val'
  end

  ruby_version_is ''...'3.4' do
    it 'maintains insertion order' do
      hash = { 1 => 1, 2 => 2, 3 => 3, 'four' => 4, :five => 5 }
      hash.inspect.should == '{1=>1, 2=>2, 3=>3, "four"=>4, :five=>5}'
      hash['six'] = 6
      hash.inspect.should == '{1=>1, 2=>2, 3=>3, "four"=>4, :five=>5, "six"=>6}'
      hash[2] = 'two'
      hash.inspect.should == '{1=>1, 2=>"two", 3=>3, "four"=>4, :five=>5, "six"=>6}'
      hash[2] = nil
      hash.inspect.should == '{1=>1, 2=>nil, 3=>3, "four"=>4, :five=>5, "six"=>6}'
      hash[2] = 'two'
      hash.inspect.should == '{1=>1, 2=>"two", 3=>3, "four"=>4, :five=>5, "six"=>6}'
      hash.delete(2)
      hash.inspect.should == '{1=>1, 3=>3, "four"=>4, :five=>5, "six"=>6}'
      hash[2] = 2
      hash.inspect.should == '{1=>1, 3=>3, "four"=>4, :five=>5, "six"=>6, 2=>2}'
    end
  end

  ruby_version_is '3.4' do
    it 'maintains insertion order' do
      hash = { 1 => 1, 2 => 2, 3 => 3, 'four' => 4, :five => 5 }
      hash.inspect.should == '{1 => 1, 2 => 2, 3 => 3, "four" => 4, five: 5}'
      hash['six'] = 6
      hash.inspect.should == '{1 => 1, 2 => 2, 3 => 3, "four" => 4, five: 5, "six" => 6}'
      hash[2] = 'two'
      hash.inspect.should == '{1 => 1, 2 => "two", 3 => 3, "four" => 4, five: 5, "six" => 6}'
      hash[2] = nil
      hash.inspect.should == '{1 => 1, 2 => nil, 3 => 3, "four" => 4, five: 5, "six" => 6}'
      hash[2] = 'two'
      hash.inspect.should == '{1 => 1, 2 => "two", 3 => 3, "four" => 4, five: 5, "six" => 6}'
      hash.delete(2)
      hash.inspect.should == '{1 => 1, 3 => 3, "four" => 4, five: 5, "six" => 6}'
      hash[2] = 2
      hash.inspect.should == '{1 => 1, 3 => 3, "four" => 4, five: 5, "six" => 6, 2 => 2}'
    end
  end

  ruby_version_is ''...'3.4' do
    it 'can delete the last key' do
      hash = {}
      hash.inspect.should == '{}'
      hash.size.should == 0
      hash[1] = 1
      hash.inspect.should == '{1=>1}'
      hash.size.should == 1
      hash.delete(1)
      hash.inspect.should == '{}'
      hash.size.should == 0
    end
  end

  ruby_version_is '3.4' do
    it 'can delete the last key' do
      hash = {}
      hash.inspect.should == '{}'
      hash.size.should == 0
      hash[1] = 1
      hash.inspect.should == '{1 => 1}'
      hash.size.should == 1
      hash.delete(1)
      hash.inspect.should == '{}'
      hash.size.should == 0
    end
  end

  it 'can be compared for equality' do
    {}.should == {}
    { 1 => 1 }.should == { 1 => 1 }
    hash = { 1 => 'one', :two => 2, 'three' => 3 }
    hash.should == hash
    hash.should == { 1 => 'one', :two => 2, 'three' => 3 }
    hash.delete(1)
    hash.delete(:two)
    hash.delete('three')
    hash.should == {}
  end

  it 'can be iterated over' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    keys = []
    vals = []
    r =
      hash.each do |key, val|
        keys << key
        vals << val
      end
    keys.should == [1, 2, 3]
    vals.should == %w[one two three]
    r.should == hash
  end

  it 'raises an error when adding a new key while iterating' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    -> { hash.each { |key, val| hash[4] = 'four' } }.should raise_error(
                 RuntimeError,
                 "can't add a new key into hash during iteration",
               )
  end

  it 'can modify an entry during iteration' do
    hash = { 1 => 'one' }
    vals = []
    hash.each do |key, val|
      hash[1] = 'ONE'
      vals << val
    end
    vals.should == ['one']
    hash.should == { 1 => 'ONE' }
    hash.size.should == 1
  end

  it 'can delete the only key during iteration' do
    hash = { 1 => 'one' }
    vals = []
    hash.each do |key, val|
      hash.delete(1)
      vals << val
    end
    vals.should == ['one']
    hash.should == {}
    hash.size.should == 0
  end

  it 'can delete the current key during iteration' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    vals = []
    hash.each do |key, val|
      hash.delete(1)
      vals << val
    end
    vals.should == %w[one two three]
    hash.should == { 2 => 'two', 3 => 'three' }
    hash.size.should == 2
  end

  it 'can delete a future key during iteration' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    vals = []
    hash.each do |key, val|
      hash.delete(2)
      vals << val
    end
    vals.should == %w[one three]
    hash.should == { 1 => 'one', 3 => 'three' }
    hash.size.should == 2
  end

  it 'does not revisit earlier keys after deleting the current tail' do
    hash = { first: 1, tail: 2 }
    seen = []
    hash.each do |key, _|
      seen << key
      hash.delete(key) if key == :tail
    end
    seen.should == %i[first tail]
  end

  it 'continues after deleting the current key and several successors before collection' do
    hash = { first: 1, second: 2, third: 3, fourth: 4, fifth: 5 }
    seen = []
    hash.each do |key, _|
      seen << key
      if key == :first
        hash.delete(:first)
        hash.delete(:second)
        hash.delete(:third)
        GC.start
      end
    end
    seen.should == %i[first fourth fifth]
    hash.keys.should == %i[fourth fifth]
    hash[:last] = 6
    hash.keys.should == %i[fourth fifth last]
  end

  it 'can delete all keys during iteration' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    vals = []
    hash.each do |key, val|
      hash.delete(1)
      hash.delete(2)
      hash.delete(3)
      vals << val
    end
    vals.should == ['one']
    hash.should == {}
    hash.size.should == 0
  end

  it 'can return its keys' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    hash.keys.should == [1, 2, 3]
  end

  it 'can return its values' do
    hash = { 1 => 'one', 2 => 'two', 3 => 'three' }
    hash.values.should == %w[one two three]
  end

  describe '#key?' do
    it 'returns true if the key exists' do
      h = { 1 => 1 }
      h.key?(1).should == true
    end

    it 'returns false if the key does not exist' do
      h = { 1 => 1 }
      h.key?(2).should == false
    end

    it 'returns false if the key does not exist, even if there is a default hash value' do
      h = Hash.new(2)
      h[1].should == 2
      h.key?(1).should == false
      h = Hash.new { 2 }
      h[1].should == 2
      h.key?(1).should == false
    end
  end

  it 'handles two keys with the same hash' do
    class MyDumbKey
      def hash
        111
      end
    end

    a = MyDumbKey.new
    b = MyDumbKey.new
    h = { a => 1, b => 2 }
    h[a].should_not == h[b]
  end

  it "handles two identical keys when #eql? isn't reflexive" do
    x = mock('x')
    x.should_receive(:hash).at_least(1).and_return(42)
    x.stub!(:eql?).and_return(false)
    hash = { x => 1 }
    hash[x] = 2
    hash.should == { x => 2 }
  end

  it 'does not compare colliding keys again after publishing a new entry' do
    first = Object.new
    first.define_singleton_method(:hash) { 42 }
    second = Object.new
    second.define_singleton_method(:hash) { 42 }
    compared = []
    second.define_singleton_method(:eql?) do |key|
      raise 'duplicate collision check' unless compared.empty?
      compared << key
      false
    end
    hash = { first => 1 }

    hash[second] = 2
    compared.should == [first]
    hash.size.should == 2
    hash.keys.should == [first, second]
    hash.values.should == [1, 2]
  end

  it 'leaves entries unchanged when collision comparison exits' do
    first = Object.new
    first.define_singleton_method(:hash) { 42 }
    second = Object.new
    second.define_singleton_method(:hash) { 42 }
    second.define_singleton_method(:eql?) { |key| throw :collision, key }
    hash = { first => 1 }

    caught = catch(:collision) { hash[second] = 2 }
    caught.should equal(first)
    hash.size.should == 1
    hash.keys.should == [first]
  end

  it 'resumes a collision lookup after eql? removes the candidate' do
    first = Object.new
    first.define_singleton_method(:hash) { 42 }
    last = Object.new
    last.define_singleton_method(:hash) { 42 }
    query = Object.new
    query.define_singleton_method(:hash) { 42 }
    hash = { first => :first, last => :last }
    query.define_singleton_method(:eql?) do |key|
      if key.equal?(first)
        hash.delete(first)
        GC.start
        false
      else
        key.equal?(last)
      end
    end

    hash[query].should == :last
    hash.keys.should == [last]
  end

  it 'keeps the table consistent when a key hash callback clears it' do
    hash = { seed: true }
    key = Object.new
    stored = Object.new
    stored.define_singleton_method(:hash) { 42 }
    key.define_singleton_method(:eql?) { |candidate| candidate.equal?(stored) }
    inserted = false
    key.define_singleton_method(:hash) do
      unless inserted
        inserted = true
        hash.clear
        hash[stored] = false
        GC.start
      end
      42
    end

    hash[key]
    hash[key].should == false
    hash.delete(key).should == false
    hash.should be_empty
  end

  it 'ends iteration when clear removes all entries' do
    hash = { first: 1, last: 2 }
    seen = []
    hash.each do |key, _|
      seen << key
      break if seen.size > 1
      hash.clear
    end
    seen.should == [:first]
  end

  it 'keeps insertion order when compact drops entries' do
    hash = { 19 => :first, 2 => nil, 7 => :last }
    hash.compact.keys.should == [19, 7]
  end

  it 'compacts entries without hashing keys again, even when their hashes changed' do
    calls = 0
    code = 42
    drop = Object.new
    keep = Object.new
    [drop, keep].each do |key|
      key.define_singleton_method(:hash) do
        calls += 1
        code
      end
    end
    hash = { drop => nil, keep => false }
    code = 43
    calls = 0

    hash.compact.keys.should == [keep]
    hash.compact!.should equal(hash)
    hash.keys.should == [keep]
    hash.values.should == [false]
    hash.compact!.should == nil
    calls.should == 0
  end

  it 'keeps suspended equality comparisons separate across fibers' do
    value = Object.new
    value.define_singleton_method(:==) do |_other|
      Fiber.yield(:paused)
      false
    end
    left = { key: value }
    right = { key: Object.new }
    first = Fiber.new { left == right }
    second = Fiber.new { left == right }

    first.resume.should == :paused
    second.resume.should == :paused
    GC.start
    first.resume.should == false
    second.resume.should == false
    left[:new] = 2
    left.keys.should == %i[key new]
  end

  it 'keeps suspended Hash and Array digests separate across fibers' do
    item = Object.new
    item.define_singleton_method(:hash) do
      Fiber.yield(:paused)
      42
    end

    [{ key: item }, [item]].each do |collection|
      first = Fiber.new { collection.hash }
      second = Fiber.new { collection.hash }
      first.resume.should == :paused
      second.resume.should == :paused
      GC.start
      digest = first.resume
      digest.should be_kind_of(Integer)
      second.resume.should == digest
    end
  end

  it 'omits the separator for entries removed during inspection' do
    hash = {}
    object = Object.new
    object.define_singleton_method(:inspect) do
      hash.delete(:last)
      Fiber.yield(:paused)
      'rendered'
    end
    hash[:first] = object
    hash[:last] = 2
    fiber = Fiber.new { hash.inspect }

    fiber.resume.should == :paused
    GC.start
    fiber.resume.should == '{first: rendered}'
    hash[:new] = 3
    hash.keys.should == %i[first new]
  end

  it 'keeps entry keys and replacement values alive through collection' do
    hash =
      Fiber
        .new do
          key = [String.new('key')]
          result = { key => [String.new('old')] }
          result[key] = [String.new('replacement')]
          result
        end
        .resume

    GC.start
    hash.keys.should == [['key']]
    hash[['key']].should == ['replacement']
  end

  describe 'merge/update' do
    it 'creates a new copy of the hash with the given hashes merged in' do
      h = { 0 => 0, 1 => 1 }
      h.merge({ 2 => 2 }, { 3 => 3, 1 => 10 }).should == { 0 => 0, 1 => 10, 2 => 2, 3 => 3 }
      h.update({ 2 => 2 }, { 3 => 3, 1 => 10 }).should == { 0 => 0, 1 => 10, 2 => 2, 3 => 3 }
    end

    it 'continues with surviving entries and later operands after a conflict suspends' do
      source = { first: 2, removed: 3, last: String.new('held') }
      later = { later: 4 }
      original = { first: nil }
      fiber =
        Fiber.new do
          original.merge(source, later) do |key, old, incoming|
            [key, old].should == [:first, nil]
            source.delete(:removed)
            Fiber.yield(:paused)
            incoming
          end
        end

      fiber.resume.should == :paused
      -> { source[:new] = 5 }.should raise_error(RuntimeError, "can't add a new key into hash during iteration")
      GC.start
      fiber.resume.should == { first: 2, last: 'held', later: 4 }
      original.should == { first: nil }
      source[:new] = 5
      source.keys.should == %i[first last new]
    end
  end

  describe 'merge!' do
    it 'merges given hashes into self, changing self in-place' do
      h = { 0 => 0, 1 => 1 }
      h.merge!({ 2 => 2 }, { 3 => 3, 1 => 10 })
      h.should == { 0 => 0, 1 => 10, 2 => 2, 3 => 3 }
    end
  end

  describe '#values_at' do
    it 'return default value of key not in hash' do
      h = { a: 1, b: 2 }
      h.default = 3
      h.values_at(:a, :b, :c).should == [1, 2, 3]
    end
  end

  describe '#value?' do
    it 'work with falsey values' do
      h = { nil => :a }
      h.value?(:a).should == true
    end

    it 'finds a surviving value after a comparison deletes entries and suspends' do
      hash = {}
      callback = Object.new
      callback.define_singleton_method(:==) do |_other|
        hash.delete(:callback)
        hash.delete(:skip)
        Fiber.yield(:paused)
        false
      end
      hash[:callback] = callback
      hash[:skip] = nil
      hash[:last] = String.new('held')
      fiber = Fiber.new { hash.value?(String.new('held')) }

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == true
    end
  end

  it 'uses Ruby truthiness and the subset value as the receiver of equality' do
    narrower = Object.new
    wider = Object.new
    narrower.define_singleton_method(:==) { |other| :match if other.equal?(wider) }
    wider.define_singleton_method(:==) { |_| nil }
    small = { key: narrower }
    large = { key: wider, extra: 1 }

    small.value?(wider).should == true
    large.value?(narrower).should == false
    (small < large).should == true
    (large > small).should == true
    ({ key: wider } <= small).should == false
  end

  it 'coerces a strict subset operand once' do
    conversions = 0
    operand = Object.new
    operand.define_singleton_method(:to_hash) do
      conversions += 1
      { key: 1, extra: 2 }
    end

    ({ key: 1 } < operand).should == true
    conversions.should == 1
  end

  describe '#each' do
    it 'keeps the outer iteration active after a nested iteration exits' do
      hash = { a: 1 }
      hash.each do
        hash.each { break }
        -> { hash[:b] = 2 }.should raise_error(RuntimeError, "can't add a new key into hash during iteration")
      end
      hash[:b] = 2
      hash.keys.should == %i[a b]
    end

    it 'can return without leaving the hash in a bad state' do
      def first_key(h)
        h.each { |k, v| return k }
      end
      hash = { a: 1 }
      first_key(hash)
      -> { hash[:b] = 2 }.should_not raise_error
    end

    it 'can raise an exception without leaving the hash in a bad state' do
      class IgnoreThisError < StandardError
      end
      def first_key(h)
        h.each { |k, v| raise IgnoreThisError }
      end
      hash = { a: 1 }
      begin
        first_key(hash)
      rescue StandardError
      end
      -> { hash[:b] = 2 }.should_not raise_error
    end
  end

  describe '#delete_if and #keep_if' do
    %i[delete_if keep_if].each do |method|
      it "keeps #{method} active after clearing the hash in the block" do
        hash = { a: 1 }
        run = -> do
          hash.public_send(method) do
            hash.clear
            hash[:b] = 2
          end
        end
        run.should raise_error(RuntimeError, "can't add a new key into hash during iteration")
        hash[:b] = 2
        hash.keys.should == [:b]
      end
    end
  end

  describe '#to_h' do
    it 'keeps the partial result when pair coercion suspends and changes the source' do
      hash = { first: 1, second: 2, last: 3 }
      pair = Object.new
      pair.define_singleton_method(:to_ary) do
        hash.delete(:second)
        hash.delete(:last)
        Fiber.yield(:paused)
        [:converted, 2]
      end
      fiber = Fiber.new { hash.to_h { |key, _value| key == :first ? [:first, String.new('held')] : pair } }

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == { first: 'held', converted: 2 }
      hash[:new] = 4
      hash.keys.should == %i[first new]
    end
  end

  describe '#replace' do
    it 'does nothing if called with self' do
      h = { foo: 'bar' }
      id_was = h.object_id
      h.replace(h).should == { foo: 'bar' }
      h.object_id.should == id_was
    end
  end

  it 'copies cached entries during dup and replace without calling key hash methods' do
    key = Object.new
    calls = 0
    key.define_singleton_method(:hash) do
      calls += 1
      42
    end
    source = { key => :held }
    calls = 0

    source.dup.keys.should == [key]
    {}.replace(source).keys.should == [key]
    calls.should == 0
  end

  it 'keeps the original buckets when rebuilding raises after an earlier key' do
    first = Object.new
    second = Object.new
    rebuilding = false
    first.define_singleton_method(:hash) { rebuilding ? 43 : 42 }
    second.define_singleton_method(:hash) do
      raise 'from hash' if rebuilding
      0
    end
    hash = { first => :first, second => :second }

    rebuilding = true
    -> { hash.rehash }.should raise_error(RuntimeError, 'from hash')
    rebuilding = false
    hash[first].should == :first
    hash[second].should == :second
    hash[:new] = true
    hash.keys.should == [first, second, :new]
  end

  describe '#compare_by_identity' do
    it 'rehashes and finds nil and boolean keys by their tagged identities' do
      hash = { nil => :nil_key, true => :true_key, false => :false_key }
      hash.compare_by_identity
      hash[nil].should == :nil_key
      hash[true].should == :true_key
      hash[false].should == :false_key
      hash[true] = :updated
      hash.delete(false).should == :false_key
      hash.values.should == %i[nil_key updated]
    end

    it 'handles equal floats as if having the same identity' do
      h = {}
      h.compare_by_identity
      h[0.0] = :a
      h[0.0] = :b
      h.size.should == 1
      h[0.0].should == :b
    end
  end

  describe 'copied defaults' do
    it 'traces a default value and a default proc through copies after collection' do
      copies =
        Fiber
          .new do
            value_copy = Hash.new(String.new('value')).dup
            captured = String.new('captured')
            with_proc = Hash.new { |_, key| [captured, key] }
            [value_copy, {}.replace(with_proc), with_proc.compact, Hash[with_proc]]
          end
          .resume

      GC.start
      copies[0][:missing].should == 'value'
      copies[1][:missing].should == ['captured', :missing]
      copies[2][:missing].should == ['captured', :missing]
      copies[3][:missing].should == nil
    end
  end

  describe '#[]' do
    it 'propagates an exit from an overridden default after fiber suspension' do
      hash = { present: false }
      hash.define_singleton_method(:default) do |key|
        Fiber.yield(:paused)
        throw :from_default, key
      end
      fiber = Fiber.new { catch(:from_default) { hash[String.new('missing')] } }

      hash[:present].should == false
      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == 'missing'
    end
  end

  describe '#dig' do
    it 'keeps a default result alive while checking for a dynamic dig method' do
      klass =
        Class.new do
          def respond_to_missing?(name, include_private = false)
            return super unless name == :dig
            Fiber.yield(:paused)
            true
          end

          def method_missing(name, *arguments)
            return super unless name == :dig
            arguments
          end
        end
      fiber = Fiber.new { Hash.new { klass.new }.dig(:missing, :nested, String.new('held')) }

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == [:nested, 'held']
    end
  end

  describe '#fetch' do
    it 'warns "block supersedes default value argument" when both default and block are given even if the key is present' do
      h = { 'a' => 1 }
      -> { h.fetch('a', 'default') { 'block' } }.should complain(/block supersedes default value argument/)
    end
  end

  describe '#slice' do
    it 'reads later requested keys after a key hash callback changes the source' do
      hash = { later: false }
      key = Object.new
      update = false
      key.define_singleton_method(:hash) do
        if update
          hash[:later] = :updated
          GC.start
        end
        42
      end
      hash[key] = nil
      update = true

      result = hash.slice(key, :later, :absent)
      result.keys.should == [key, :later]
      result.values.should == [nil, :updated]
    end
  end

  describe '#fetch_values' do
    it 'keeps fetched values across suspension and looks up later keys on the current hash' do
      hash = { first: String.new('held') }
      missing = Object.new
      count = ->(*arguments) { arguments.size }
      many = Array.new(150, :argument)
      fiber =
        Fiber.new do
          hash.fetch_values(:first, missing, :later) do |key|
            key.should equal(missing)
            hash.clear
            hash[:later] = nil
            Fiber.yield(:paused)
            count.call(*many)
          end
        end

      fiber.resume.should == :paused
      GC.start
      fiber.resume.should == ['held', 150, nil]
    end
  end
end
