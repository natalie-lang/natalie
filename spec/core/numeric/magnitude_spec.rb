require_relative "../../spec_helper"

describe "Numeric#magnitude" do
  it "is an alias of Numeric#abs" do
    NATFIXME 'is an alias of Numeric#abs', exception: SpecFailedException do
      Numeric.instance_method(:magnitude).should == Numeric.instance_method(:abs)
    end
  end
end
