require_relative '../../spec_helper'

describe "Hash#length" do
  it "is an alias of Hash#size" do
    NATFIXME 'is an alias of Hash#size', exception: SpecFailedException do
      Hash.instance_method(:size).should == Hash.instance_method(:length)
    end
  end
end
