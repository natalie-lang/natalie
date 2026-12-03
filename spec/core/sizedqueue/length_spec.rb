require_relative '../../spec_helper'

describe "SizedQueue#length" do
  it "is an alias of SizedQueue#size" do
    NATFIXME 'is an alias of SizedQueue#size', exception: SpecFailedException do
      SizedQueue.instance_method(:length).should == SizedQueue.instance_method(:size)
    end
  end
end
