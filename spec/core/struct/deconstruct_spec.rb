require_relative '../../spec_helper'

describe "Struct#deconstruct" do
  it "is an alias of Struct#to_a" do
    NATFIXME 'is an alias of Struct#to_a', exception: NameError, message: 'undefined method \'deconstruct\'' do
      Struct.instance_method(:deconstruct).should == Struct.instance_method(:to_a)
    end
  end
end
