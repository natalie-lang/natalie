require_relative '../spec_helper'

describe 'Kernel' do
  describe '#format' do
    it 'preserves embedded null bytes in literal text around floating-point fields' do
      format("a\0%.1f\0b", 1.0).should == "a\0" + "1.0\0b"
    end
  end

  describe '#system' do
    it 'passes spawn options through with exception: true without modifying the options' do
      options = { exception: true, chdir: __dir__ }.freeze
      system('test', '-f', 'kernel_test.rb', options).should == true
    end
  end

  describe '#tap' do
    it 'keeps the receiver alive across a collection in the block' do
      yielded_id = nil
      result =
        String
          .new('receiver')
          .tap do |receiver|
            yielded_id = receiver.object_id
            GC.start
            :ignored_block_result
          end
      result.should == 'receiver'
      result.object_id.should == yielded_id
    end

    it 'propagates the original exception through ensure on both sides of the block call' do
      exception = RuntimeError.new('from tap')
      events = []
      begin
        begin
          :receiver.tap do
            begin
              raise exception
            ensure
              events << :block_ensure
            end
          end
        ensure
          events << :caller_ensure
        end
      rescue RuntimeError => caught
        caught.should equal(exception)
        $!.should equal(exception)
        events << :rescue
      end
      events.should == %i[block_ensure caller_ensure rescue]
    end

    it 'preserves a non-local return through ensure' do
      events = []
      return_from_tap =
        lambda do
          begin
            :receiver.tap { |value| return value }
          ensure
            events << :ensure
          end
          :unreachable
        end

      return_from_tap.call.should == :receiver
      events.should == [:ensure]
    end

    it 'preserves break and throw across the block call' do
      :receiver.tap { break :break_value }.should == :break_value
      catch(:tag) { :receiver.tap { throw :tag, :throw_value } }.should == :throw_value
    end
  end

  describe '#loop' do
    it 'propagates a StopIteration raised by the result method' do
      stop = StopIteration.new
      result_error = StopIteration.new('from result')
      stop.define_singleton_method(:result) { raise result_error }

      caught = nil
      begin
        loop { raise stop }
      rescue StopIteration => error
        caught = error
      end
      caught.should equal(result_error)
    end

    it 'propagates a break after running ensure' do
      events = []
      result =
        loop do
          begin
            break :result
          ensure
            events << :ensure
          end
        end
      result.should == :result
      events.should == [:ensure]
    end

    it 'propagates throw to the matching catch' do
      catch(:finished) { loop { throw :finished, :result } }.should == :result
    end
  end

  describe '#enum_for' do
    it 'returns a new Enumerator created by calling the given method' do
      a = [1, 2, 3]
      enum = a.enum_for(:each)
      enum.should be_an_instance_of(Enumerator)
      enum.to_a.should == [1, 2, 3]
    end
  end

  describe '#is_a?' do
    it 'returns false with a module and itself' do
      Enumerable.is_a?(Enumerable).should == false
    end

    it 'returns true with the Module object and itself' do
      Module.is_a?(Module).should == true
    end

    it 'returns true with a module and the Module object' do
      Enumerable.is_a?(Module).should == true
    end

    it 'returns true with the Class object and the Module object' do
      Class.is_a?(Module).should == true
    end

    it 'returns true with the Module object and the Class object' do
      Module.is_a?(Class).should == true
    end
  end

  describe '#instance_of?' do
    it 'can be bound to BasicObject' do
      klass = Class.new(BasicObject) { define_method :instance_of?, Kernel.instance_method(:instance_of?) }
      klass.new.instance_of?(klass).should == true
    end
  end

  describe '#sleep' do
    it 'sleeps the number of seconds' do
      t_start = Process.clock_gettime(Process::CLOCK_MONOTONIC_RAW)
      sleep 1
      t_end = Process.clock_gettime(Process::CLOCK_MONOTONIC_RAW)
      (t_end - t_start).should >= 0.9
      (t_end - t_start).should <= 1.2

      t_start = Process.clock_gettime(Process::CLOCK_MONOTONIC_RAW)
      sleep 0.1
      t_end = Process.clock_gettime(Process::CLOCK_MONOTONIC_RAW)
      (t_end - t_start).should >= 0.01
      (t_end - t_start).should <= 0.3
    end
  end

  describe '#redo' do
    it 'works with loops' do
      a = []
      loop do
        a << 1
        redo if a.size < 2 # restart the loop
        a << 2
        break if a.size >= 3
      end
      a.should == [1, 1, 2]
    end

    it 'works with each' do
      a = []
      [1, 2, 3].each do |i|
        a << i
        redo if a.size < 2 # restart the loop
      end
      a.should == [1, 1, 2, 3]
    end

    it 'works within a File block' do
      a = []
      File.open('test/support/file.txt') do
        a << 1
        redo if a.size < 2
      end
      a.should == [1, 1]
    end

    it 'works in a Proc' do
      a = []
      p =
        Proc.new do
          a << 1
          redo if a.size < 2
        end
      p.call
      a.should == [1, 1]
    end
  end

  describe '#p' do
    it 'returns the argument' do
      result = nil
      (-> { result = p([1, 2, 3]) }).should output("[1, 2, 3]\n")
      result.should == [1, 2, 3]
    end
  end

  describe '#Complex' do
    it 'raises error with extra keywords' do
      -> { Complex(1, foo: 2, bar: 3) }.should raise_error(ArgumentError, 'unknown keywords: :foo, :bar')
    end
  end

  describe '#Array' do
    it 'tries to_a after a speculative to_ary reaches the default missing method' do
      value = Object.new
      def value.method_missing(name, *args)
        return [42] if name == :to_a
        super
      end

      Array(value).should == [42]
    end
  end

  describe '#Hash' do
    it 'checks to_hash before using the empty Array fallback' do
      value = []
      def value.to_hash
        { converted: true }
      end

      Hash(value).should == { converted: true }
    end

    it 'propagates a throw from an advertised conversion through ensure' do
      calls = []
      value = Object.new
      value.define_singleton_method(:respond_to_missing?) do |name, private_methods|
        name == :to_hash && private_methods
      end
      value.define_singleton_method(:method_missing) do |name, *args|
        super(name, *args) unless name == :to_hash
        throw :conversion, :result
      ensure
        calls << name
      end

      catch(:conversion) { Hash(value) }.should == :result
      calls.should == [:to_hash]
    end
  end

  describe '#String' do
    it 'prefers a private to_str to to_s' do
      value =
        Class
          .new do
            def to_s
              raise 'unexpected to_s'
            end

            private

            def to_str
              'converted'
            end
          end
          .new

      String(value).should == 'converted'
    end
  end

  describe '#Float' do
    it 'only accepts true or false as exception argument' do
      -> { Float('1.0', exception: nil) }.should raise_error(ArgumentError, 'expected true or false as exception: nil')
      obj = Object.new
      -> { Float('1.0', exception: obj) }.should raise_error(
                   ArgumentError,
                   "expected true or false as exception: #{obj}",
                 )
    end

    it 'raises error with extra keywords' do
      -> { Float(1, foo: 2, bar: 3) }.should raise_error(ArgumentError, 'unknown keywords: :foo, :bar')
    end
  end

  describe '#Rational' do
    it 'raises error with extra keywords' do
      -> { Rational(1, foo: 2, bar: 3) }.should raise_error(ArgumentError, 'unknown keywords: :foo, :bar')
    end
  end
end

describe 'Kernel#exit and #abort' do
  def system_exit_details
    yield
  rescue SystemExit => e
    [e.status, e.message]
  end

  it 'raises SystemExit with the exit message' do
    [[[], 0], [[true], 0], [[false], 1], [[3], 3]].each do |args, status|
      system_exit_details { exit(*args) }.should == [status, 'exit']
    end
    system_exit_details { abort }.should == [1, 'exit']
  end

  it 'converts the exit status with to_int' do
    -> { exit('x') }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
  end
end

describe 'Kernel#extend' do
  it 'checks every argument before extending in reverse order' do
    order = []
    a = Module.new { define_singleton_method(:extended) { |_| order << :a } }
    b = Module.new { define_singleton_method(:extended) { |_| order << :b } }
    obj = Object.new
    -> { obj.extend(a, Object) }.should raise_error(TypeError, 'wrong argument type Class (expected Module)')
    order.should == []
    obj.extend(a, b)
    order.should == %i[b a]
    obj.singleton_class.ancestors.take(3).should == [obj.singleton_class, a, b]
  end
end
