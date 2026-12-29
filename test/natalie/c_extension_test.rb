# skip-ruby

require_relative '../spec_helper'

$c_extension_fixture_fail_initialization = true
begin
  require_relative '../support/c_extension/bridge'
rescue RuntimeError => error
  failed_setup = error.message
end
loaded = require_relative '../support/c_extension/bridge'

describe 'C extension calls' do
  it 'loads dependencies in initializer order and retries after an exception' do
    failed_setup.should == 'extension setup failed'
    loaded.should == true
    CExtensionFixture::SETUP_RESULT.should == 4
    (require_relative '../support/c_extension/bridge').should == false
  end

  it 'traces Ruby values from C typed data, including subclass instances' do
    subclass = Class.new(CExtensionFixture)
    object = Fiber.new { subclass.new(String.new('only referenced by C data')) }.resume
    GC.start
    object.value.should == 'only referenced by C data'
  end

  it 'calls back to Ruby and restores the outer C frame' do
    CExtensionFixture.twice(-> { CExtensionFixture.twice(-> { 2 }) }).should == 8
  end

  it 'handles break and throw across C-backed blocks' do
    events = []
    iterator = Object.new
    iterator.define_singleton_method(:each) do |&block|
      block.call(:first)
      events << :continued
    ensure
      events << :ensured
    end
    CExtensionFixture.first_yield(iterator).should == :first
    events.should == [:ensured]
    CExtensionFixture.catch_from_callback(->(tag) { throw tag, 42 }).should == 42
  end

  it 'slices and pops an array through its C API' do
    array = [1, 2, 3]
    CExtensionFixture.array_stack(array, 1, 8).should == [[2, 3], 3]
    CExtensionFixture.array_stack(array, -1, 1).should == [nil, 2]
    array.should == [1]
  end

  it 'returns uncaught callback exceptions through the checked Ruby call' do
    -> { CExtensionFixture.twice(-> { raise 'callback' }) }.should raise_error(RuntimeError, 'callback')
  end

  it 'handles an exception after a fiber switches and returns to the original C frame' do
    inner =
      Fiber.new do
        CExtensionFixture.twice(
          -> do
            Fiber.yield :waiting
            raise 'resumed'
          end,
        )
      end
    CExtensionFixture.protect(inner).should == :waiting
    CExtensionFixture.twice(-> { 2 }).should == 4
    CExtensionFixture.protect(inner).message.should == 'resumed'
  end

  it 'allows a Ruby callback to wait for another thread running C' do
    callback = -> { Thread.new { CExtensionFixture.twice(-> { 2 }) }.value }
    CExtensionFixture.twice(callback).should == 8
  end

  it 'reenters Ruby from a blocking C call and restores the native frame on errors' do
    callback = -> { Thread.new { CExtensionFixture.twice(-> { 2 }) }.value }
    CExtensionFixture.blocking_callback(callback).should == 4
    -> { CExtensionFixture.blocking_callback(-> { raise 'blocking callback' }) }.should raise_error(
                 RuntimeError,
                 'blocking callback',
               )
    CExtensionFixture.blocking_callback(-> { 9 }).should == 9
  end

  it 'calls a native unblock function when another Ruby thread interrupts the call' do
    thread =
      Thread.new do
        Thread.current.report_on_exception = false
        CExtensionFixture.blocking_wait
      end
    Thread.pass while thread.status == 'run'
    thread.wakeup
    thread.value.should == true
  end

  it 'interrupts native IO waits with RUBY_UBF_IO' do
    IO.pipe do |reader, writer|
      thread = Thread.new { CExtensionFixture.blocking_io(reader.fileno) }
      Thread.pass while thread.status == 'run'
      thread.wakeup until thread.join(0.01)
      thread.value.should == true
    end
  end

  it 'interns encoded bytes while a Ruby reference remains live' do
    text = ['header', 123].join("\0")
    value = CExtensionFixture.intern_utf8(text)
    value.should == text
    value.frozen?.should == true
    value.encoding.should == Encoding::UTF_8
    GC.start
    CExtensionFixture.intern_utf8(text.dup).should equal(value)
  end

  it 'delivers a Ruby exception queued during a native blocking call' do
    thread =
      Thread.new do
        CExtensionFixture.blocking_wait
      rescue RuntimeError => error
        error.message
      end
    Thread.pass while thread.status == 'run'
    thread.raise 'native interrupt'
    thread.value.should == 'native interrupt'
  end

  it 'converts a multibyte character split across native input buffers' do
    result = CExtensionFixture.convert_chunks("\xC3".b, "\xA9".b)
    result.encoding.should == Encoding::UTF_16LE
    result.bytes.should == [0xE9, 0]
  end

  it 'converts the full unsigned integer range for native callers' do
    maximum = (1 << 64) - 1
    CExtensionFixture.unsigned_integer(maximum).should == maximum
    CExtensionFixture.unsigned_integer(-1).should == maximum
    CExtensionFixture.unsigned_integer(-305_419_897).should == (1 << 64) - 305_419_897
    -> { CExtensionFixture.unsigned_integer(maximum + 1) }.should raise_error(RangeError)
  end

  it 'checks the bounds of unsigned shorts for native callers' do
    CExtensionFixture.checked_ushort(65_535).should == 65_535
    CExtensionFixture.checked_ushort(-32_768).should == 32_768
    -> { CExtensionFixture.checked_ushort(65_536) }.should raise_error(RangeError)
    -> { CExtensionFixture.checked_ushort(-32_769) }.should raise_error(RangeError)
  end

  it 'applies native arithmetic to the pair returned by coerce' do
    right = Object.new
    def right.coerce(left) = [left, 3]

    CExtensionFixture.coerce_add(2, right).should == 5
    -> { CExtensionFixture.coerce_add(2, Object.new) }.should raise_error(TypeError)
    def right.coerce(left) = [left]

    -> { CExtensionFixture.coerce_add(2, right) }.should raise_error(TypeError, 'coerce must return [x, y]')
  end

  it 'grows a native string buffer without overwriting bytes written by C' do
    CExtensionFixture.native_string_buffer.should == 'ab'
  end

  it 'collects native rest arguments before trailing arguments and keywords' do
    block = -> { :called }
    result = CExtensionFixture.scan_args_with_rest(1, 2, 3, 4, 5, flag: true, &block)
    result[0, 5].should == [1, 2, [3, 4], 5, { flag: true }]
    result.last.call.should == :called
    CExtensionFixture.scan_args_with_rest(1, 2).should == [1, nil, [], 2, nil, nil]
    -> { CExtensionFixture.scan_args_with_rest(1) }.should raise_error(ArgumentError)
  end

  it 'appends encoded native bytes even when the source is inside a growing buffer' do
    [16, 64].each do |length|
      string = 'a' + 'b' * length
      CExtensionFixture.append_encoded(string, string).should equal(string)
      string.should == 'a' + 'b' * (length * 2)
    end
    string = 'a'.b
    CExtensionFixture.append_encoded(string, "x\0b".b).should == "a\0b".b
    CExtensionFixture.append_encoded(string, 'xé').encoding.should == Encoding::UTF_8
    -> do
      CExtensionFixture.locked_string(string) { |value| CExtensionFixture.append_encoded(value, 'xy') }
    end.should raise_error(RuntimeError)
    -> { CExtensionFixture.append_encoded(string.freeze, 'xy') }.should raise_error(FrozenError)
  end

  it 'prevents Ruby from mutating a temporarily locked native buffer' do
    string = String.new('ab')
    -> { CExtensionFixture.locked_string(string) { |value| value << 'c' } }.should raise_error(
                 RuntimeError,
                 "can't modify string; temporarily locked",
               )
    (string << 'c').should == 'abc'
  end

  it 'passes each value yielded by a Ruby block back to C' do
    emitter = Object.new
    def emitter.each
      yield
      yield 1, 2
    end
    CExtensionFixture.collect_yields(emitter).should == [[], [1, 2]]
  end

  it 'passes seven positional arguments to a fixed-arity C method' do
    values = (1..7).to_a
    CExtensionFixture.seven_args(*values).should == values
    -> { CExtensionFixture.seven_args(*values.take(6)) }.should raise_error(ArgumentError)
  end

  it 'distinguishes an unset native property from one set to nil' do
    object = Object.new
    CExtensionFixture.native_property_defined(object).should == false
    CExtensionFixture.set_native_property(object, nil)
    CExtensionFixture.native_property_defined(object).should == true
  end

  it 'applies the remaining arguments after deleting nil entries' do
    args = [nil, 2, nil, 3]
    CExtensionFixture.apply_arguments(->(a, b) { (a + b).to_s }, args).should == 'result: 5'
    args.should == [2, 3]
  end

  it 'keeps native instance variables alive and out of Ruby reflection' do
    object = Object.new
    object.instance_variable_set(:@visible, 1)
    Fiber.new { CExtensionFixture.set_native_property(object, String.new('native value')) }.resume
    GC.start
    CExtensionFixture.native_property(object).should == 'native value'
    object.instance_variables.should == [:@visible]
    -> { object.instance_variable_get(:native_property) }.should raise_error(NameError)
  end

  it 'packs sign, byte order, and overflow for native integer consumers' do
    big_endian = 0x11
    two_complement = 0x80
    CExtensionFixture.pack_integer(0x1234, big_endian).should == [1, "\x12\x34".b]
    CExtensionFixture.pack_integer(-0x1234, big_endian).should == [-1, "\x12\x34".b]
    CExtensionFixture.pack_integer(-0x10000, big_endian | two_complement).should == [-1, "\x00\x00".b]
    CExtensionFixture.pack_integer(0x12345, big_endian).should == [2, "\x23\x45".b]
  end
end
