require_relative '../../spec_helper'

describe "Numeric#rect" do
  it "is an alias of Numeric#rectangular" do
    NATFIXME 'is an alias of Numeric#rectangular', exception: SpecFailedException do
      Numeric.instance_method(:rect).should == Numeric.instance_method(:rectangular)
    end
  end
end
