require_relative '../../spec_helper'
require_relative '../../support/isolated_example'

describe "FrozenError.new" do
  it "should take optional receiver argument" do
    o = Object.new
    FrozenError.new("msg", receiver: o).receiver.should.equal?(o)
  end
end

describe "FrozenError#receiver" do
  it "should return frozen object that modification was attempted on" do
    NATFIXME 'should return frozen object that modification was attempted on', exception: SpecFailedException do
      o = Object.new.freeze
      begin
        def o.x; end
      rescue => e
        e.should.is_a?(FrozenError)
        e.receiver.should.equal?(o)
      else
        raise
      end
    end
  end
end

describe "FrozenError#message" do
  it "includes a receiver" do
    NATFIXME 'includes a receiver', exception: SpecFailedException, message: 'but got: FrozenError' do
      object = Object.new
      object.freeze

      msg_class = ruby_version_is("4.0") ? "Object" : "object"

      -> {
        def object.x; end
      }.should.raise(FrozenError, "can't modify frozen #{msg_class}: #{object}")

      object = [].freeze
      -> { object << nil }.should.raise(FrozenError, "can't modify frozen Array: []")
    end
  end
end

describe "Modifying a frozen object" do
  context "#inspect is redefined and modifies the object" do
    it "returns ... instead of String representation of object" do
      NATFIXME 'Format a frozen object whose inspect modifies it', exception: SpecFailedException, message: 'Isolated example ended with signal SEGV' do
        isolated_example(<<~'RUBY')
          object = Object.new
          def object.inspect; @a = 1 end
          def object.modify; @a = 2 end

          object.freeze

          # CRuby's message contains multiple whitespaces before '...'.
          # So handle both multiple and single whitespace.
          -> { object.modify }.should.raise(FrozenError, /can't modify frozen .*?: \s*.../)
        RUBY
      end
    end
  end
end
