require_relative '../../spec_helper'

describe "String#size" do
  it "is an alias of String#length" do
    NATFIXME 'is an alias of String#length', exception: SpecFailedException do
      String.instance_method(:size).should == String.instance_method(:length)
    end
  end
end
