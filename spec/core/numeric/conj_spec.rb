require_relative '../../spec_helper'

describe "Numeric#conj" do
  it "is an alias of Numeric#conjugate" do
    NATFIXME 'is an alias of Numeric#conjugate', exception: SpecFailedException do
      Numeric.instance_method(:conj).should == Numeric.instance_method(:conjugate)
    end
  end
end
