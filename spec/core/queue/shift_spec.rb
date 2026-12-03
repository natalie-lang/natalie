require_relative '../../spec_helper'

describe "Queue#shift" do
  it "is an alias of Queue#pop" do
    NATFIXME 'is an alias of Queue#pop', exception: SpecFailedException do
      Queue.instance_method(:shift).should == Queue.instance_method(:pop)
    end
  end
end
