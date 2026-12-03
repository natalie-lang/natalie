require_relative '../../spec_helper'

describe "Integer#magnitude" do
  it "is an alias of Integer#abs" do
    NATFIXME 'is an alias of Integer#abs', exception: SpecFailedException do
      Integer.instance_method(:magnitude).should == Integer.instance_method(:abs)
    end
  end
end
