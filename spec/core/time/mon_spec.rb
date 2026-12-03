require_relative '../../spec_helper'

describe "Time#mon" do
  it "is an alias of Time#month" do
    NATFIXME 'is an alias of Time#month', exception: SpecFailedException do
      Time.instance_method(:mon).should == Time.instance_method(:month)
    end
  end
end
