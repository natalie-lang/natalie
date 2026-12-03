require_relative '../../spec_helper'

describe "Set#<<" do
  it "is an alias of Set#add" do
    NATFIXME 'is an alias of Set#add', exception: SpecFailedException do
      Set.instance_method(:<<).should == Set.instance_method(:add)
    end
  end
end
