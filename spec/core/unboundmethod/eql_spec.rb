require_relative '../../spec_helper'

describe "UnboundMethod#eql?" do
  it "is an alias of UnboundMethod#==" do
    NATFIXME 'is an alias of UnboundMethod#==', exception: SpecFailedException do
      UnboundMethod.instance_method(:eql?).should == UnboundMethod.instance_method(:==)
    end
  end
end
