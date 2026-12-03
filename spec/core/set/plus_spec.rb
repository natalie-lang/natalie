require_relative '../../spec_helper'

describe "Set#+" do
  it "is an alias of Set#|" do
    NATFIXME 'is an alias of Set#|', exception: SpecFailedException do
      Set.instance_method(:+).should == Set.instance_method(:|)
    end
  end
end
