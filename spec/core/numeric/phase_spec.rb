require_relative '../../spec_helper'

describe "Numeric#phase" do
  it "is an alias of Numeric#arg" do
    NATFIXME 'is an alias of Numeric#arg', exception: SpecFailedException do
      Numeric.instance_method(:phase).should == Numeric.instance_method(:arg)
    end
  end
end
