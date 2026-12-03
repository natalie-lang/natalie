require_relative '../../spec_helper'

describe "Float#angle" do
  it "is an alias of Float#arg" do
    NATFIXME 'is an alias of Float#arg', exception: SpecFailedException do
      Float.instance_method(:angle).should == Float.instance_method(:arg)
    end
  end
end
