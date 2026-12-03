require_relative '../../spec_helper'

describe "Set#member?" do
  it "is an alias of Set#include?" do
    NATFIXME 'is an alias of Set#include?', exception: SpecFailedException do
      Set.instance_method(:member?).should == Set.instance_method(:include?)
    end
  end
end
