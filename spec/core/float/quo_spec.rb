require_relative '../../spec_helper'

describe "Float#quo" do
  it "is an alias of Float#fdiv" do
    NATFIXME 'is an alias of Float#fdiv', exception: SpecFailedException do
      Float.instance_method(:quo).should == Float.instance_method(:fdiv)
    end
  end
end
