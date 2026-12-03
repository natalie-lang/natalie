require_relative '../../spec_helper'

describe "FalseClass#^" do
  it "is an alias of FalseClass#|" do
    NATFIXME 'is an alias of FalseClass#|', exception: SpecFailedException do
      false.method(:^).should == false.method(:|)
    end
  end
end
