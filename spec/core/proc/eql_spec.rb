require_relative '../../spec_helper'

describe "Proc#eql?" do
  it "is an alias of Proc#==" do
    NATFIXME 'is an alias of Proc#==', exception: SpecFailedException do
      Proc.instance_method(:eql?).should == Proc.instance_method(:==)
    end
  end
end
