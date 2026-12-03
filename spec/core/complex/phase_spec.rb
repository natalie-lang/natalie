require_relative '../../spec_helper'

describe "Complex#phase" do
  it "is an alias of Complex#arg" do
    NATFIXME 'is an alias of Complex#arg', exception: SpecFailedException do
      Complex.instance_method(:phase).should == Complex.instance_method(:arg)
    end
  end
end
