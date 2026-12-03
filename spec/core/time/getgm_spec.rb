require_relative '../../spec_helper'

describe "Time#getgm" do
  it "is an alias of Time#getutc" do
    NATFIXME 'is an alias of Time#getutc', exception: SpecFailedException do
      Time.instance_method(:getgm).should == Time.instance_method(:getutc)
    end
  end
end
