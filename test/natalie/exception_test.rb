require_relative '../spec_helper'

describe 'Thread::Backtrace::Location' do
  it 'retains its path, line, and label after collection' do
    fiber =
      Fiber.new do
        line = __LINE__ + 1
        location = caller_locations(0, 1).first
        Fiber.yield(:paused)
        [location.path, location.lineno == line, location.to_s.start_with?("#{__FILE__}:#{line}:in ")]
      end

    fiber.resume.should == :paused
    GC.start
    fiber.resume.should == [__FILE__, true, true]
  end
end

describe 'caller frame selection' do
  it 'handles zero and nil lengths and checks numeric arguments before selecting frames' do
    %i[caller caller_locations].each do |name|
      send(name, 100, 0).should == []
      send(name, 0, nil).length.should == send(name, 0).length
      -> { send(name, -2) }.should raise_error(ArgumentError, 'negative level (-2)')
      -> { send(name, 100, -3) }.should raise_error(ArgumentError, 'negative size (-3)')
      -> { send(name, 0..1, 1) }.should raise_error(TypeError)
    end
  end

  it 'retains captured frames across Ruby coercion and collection' do
    level = Object.new
    def level.to_int
      GC.start
      0
    end

    caller(level, 1).size.should == 1
    caller_locations(level, 1).size.should == 1
  end
end

describe 'Exception#backtrace' do
  it 'orders caller frames and labels nested blocks by their lexical method' do
    receiver = Object.new
    def receiver.capture_nested_backtrace
      [0].map { [0].map { raise 'nested' } }
    end

    error =
      begin
        receiver.capture_nested_backtrace
      rescue RuntimeError => rescued
        rescued
      end
    # Natalie labels differ from MRI's in three ways: it reports the
    # Kernel#raise frame, omits the receiver class of builtin methods, and
    # repeats "block in" instead of counting levels.
    labels =
      error
        .backtrace
        .map { |frame| frame[/in '(.*)'$/, 1] }
        .reject { |label| label == 'raise' }
        .map { |label| label.sub(/\A\w+#/, '').sub(/\Ablock \(2 levels\) in /, 'block in block in ') }
        .take(5)

    labels.should ==
      [
        'block in block in capture_nested_backtrace',
        'map',
        'block in capture_nested_backtrace',
        'map',
        'capture_nested_backtrace',
      ]
  end

  it 'keeps deep frame storage alive and in order until both views are materialized' do
    descend =
      lambda do |depth|
        raise 'deep exception' if depth == 0
        descend.call(depth - 1)
      end
    error =
      begin
        descend.call(20)
      rescue RuntimeError => rescued
        rescued
      end

    GC.start
    strings = error.backtrace
    GC.start
    locations = error.backtrace_locations

    strings.length.should > 20
    strings.length.should == locations.length
    strings.map { |frame| frame.split(':in ', 2).first }.should ==
      locations.map { |frame| "#{frame.path}:#{frame.lineno}" }
  end

  it 'keeps the string override and cached locations after a rejected replacement' do
    error =
      begin
        raise 'original'
      rescue RuntimeError => rescued
        rescued
      end
    locations = error.backtrace_locations
    override = [String.new('override.rb:42')]

    error.set_backtrace(override).should equal(override)
    -> { error.set_backtrace(['valid.rb:1', 42]) }.should raise_error(
                 TypeError,
                 'backtrace must be an Array of String or an Array of Thread::Backtrace::Location',
               )

    GC.start
    error.backtrace.should equal(override)
    error.backtrace_locations.should equal(locations)
  end
end

describe 'Exception#dup' do
  it 'keeps the copied message, cause, and explicit backtrace across collection' do
    build_copy =
      lambda do
        cause = RuntimeError.new(String.new('the cause'))
        begin
          raise RuntimeError, String.new('the copy'), cause: cause
        rescue RuntimeError => original
          original.set_backtrace([String.new('original.rb:1')])
          original.dup
        end
      end
    fiber =
      Fiber.new do
        copy = build_copy.call
        Fiber.yield(:paused)
        [copy.message, copy.cause.message, copy.backtrace]
      end

    fiber.resume.should == :paused
    GC.start
    fiber.resume.should == ['the copy', 'the cause', ['original.rb:1']]
  end
end

describe 'Kernel#raise' do
  it 'honors an explicit nil cause when raising an exception class without a message' do
    begin
      raise 'outer error'
    rescue RuntimeError
      -> { raise ArgumentError, cause: nil }.should raise_error(ArgumentError) do |error|
        error.cause.should be_nil
      end
    end
  end

  it 'retains the explicit cause across a suspended exception conversion' do
    converter = Object.new
    def converter.exception(message)
      Fiber.yield(message)
      RuntimeError.new('converted')
    end

    fiber =
      Fiber.new do
        begin
          raise converter, nil, ['override.rb:1'], cause: ArgumentError.new('explicit cause')
        rescue RuntimeError => error
          [error.message, error.cause.message, error.backtrace]
        end
      end
    fiber.resume.should be_nil
    fiber.alive?.should == true
    GC.start
    fiber.resume.should == ['converted', 'explicit cause', ['override.rb:1']]
  end
end

describe '$@' do
  it 'returns nil if no exception has been thrown' do
    $@.should be_nil
  end
end

describe 'Errno' do
  it 'should use a default message for unknown error numbers' do
    errno = Errno.constants.map { Errno.const_get(_1)::Errno }.max + 1
    # NATFIXME: This error should be defined, but MRI doesn't appear to have it
    errno += 1 if errno == 107 && RUBY_PLATFORM.include?('darwin')
    exc = SystemCallError.new(nil, errno)
    exc.message.should =~ /Unknown error:? #{errno}/

    exc = SystemCallError.new('blah', errno)
    exc.message.should =~ /Unknown error:? #{errno} - blah/
  end

  it 'accepts negative errnos' do
    exc = SystemCallError.new(nil, -1)
    exc.message.should =~ /Unknown error:? -1/
  end

  it 'converts objects with #to_int' do
    errno = mock('errno')
    errno.should_receive(:to_int).at_least(1).times.and_return(1)
    exc = SystemCallError.new(nil, errno)
    exc.message.should == SystemCallError.new(nil, 1).message
  end

  it 'raises a TypeError if the errno cannot be converted with #to_int' do
    -> { SystemCallError.new(nil, :errno) }.should raise_error(
                 TypeError,
                 'no implicit conversion of Symbol into Integer',
               )
  end

  it 'raises a TypeError if the conversion with #to_int does not result in an Integer' do
    errno = mock('errno')
    errno.should_receive(:to_int).and_return(:not_an_int)
    -> { SystemCallError.new(nil, errno) }.should raise_error(
                 TypeError,
                 "can't convert MockObject to Integer (MockObject#to_int gives Symbol)",
               )
  end
end

describe 'Exception message methods' do
  it 'compares the raw message of exceptions with the same class' do
    klass = Class.new(StandardError) { def message = 'same' }
    klass.new('a').should_not == klass.new('b')
    klass.new('a').should == klass.new('a')
  end

  it 'returns a new string for an empty detailed message' do
    message = +''
    error = Class.new(StandardError) { define_method(:message) { message } }
    error.new.detailed_message.should_not.equal?(message)
    message.should == ''
    RuntimeError.new('').detailed_message.should == 'unhandled exception'
    RuntimeError.new('').detailed_message(highlight: true).should == "\e[1;4munhandled exception\e[m"
  end

  it 'constructs Exception.exception through initialize' do
    klass = Class.new(StandardError) { def initialize(a, b) = super("#{a}#{b}") }
    klass.exception(1, 2).message.should == '12'
  end

  it 'copies the exception when exception receives a new message' do
    error = StandardError.new('old')
    copy = error.exception('new')
    copy.should_not.equal?(error)
    [error.message, copy.message].should == %w[old new]
    error.exception.should.equal?(error)
    error.exception(error).should.equal?(error)
  end

  it 'requires to_s to return a String' do
    error = StandardError.new(Object.new.tap { |o| def o.to_s = :sym })
    -> { error.to_s }.should raise_error(TypeError, "can't convert Object to String (Object#to_s gives Symbol)")
  end
end
