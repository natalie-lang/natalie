require_relative '../../spec_helper'

describe "Complex#magnitude" do
  it "is an alias of Complex#abs" do
    NATFIXME 'is an alias of Complex#abs', exception: SpecFailedException do
      Complex.instance_method(:magnitude).should == Complex.instance_method(:abs)
    end
  end
end
