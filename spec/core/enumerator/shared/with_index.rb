require_relative '../../../spec_helper'

describe :enum_with_index, shared: true do

  require_relative '../fixtures/classes'

  before :each do
    @origin = [1, 2, 3, 4]
    @enum = @origin.to_enum
  end

  it "passes each element and its index to block" do
    a = []
    @enum.send(@method) { |o, i| a << [o, i] }
    a.should == [[1, 0], [2, 1], [3, 2], [4, 3]]
  end

  it "returns the object being enumerated when given a block" do
    NATFIXME 'returns the object being enumerated when given a block', exception: SpecFailedException, condition: ['Enumerator#each_with_index returns the object being enumerated when given a block', 'Enumerator#with_index returns the object being enumerated when given a block'].include?(MSpec.current.state.description) do
      @enum.send(@method) { |o, i| :glark }.should.equal?(@origin)
    end
  end

  it "binds splat arguments properly" do
    acc = []
    @enum.send(@method) { |*b| c,d = b; acc << c; acc << d }
    [1, 0, 2, 1, 3, 2, 4, 3].should == acc
  end

  it "returns an enumerator if no block is supplied" do
    ewi = @enum.send(@method)
    ewi.should.instance_of?(Enumerator)
    ewi.to_a.should == [[1, 0], [2, 1], [3, 2], [4, 3]]
  end
end
