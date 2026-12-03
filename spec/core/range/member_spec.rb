require_relative '../../spec_helper'

describe "Range#member?" do
  it "is an alias of Range#include?" do
    NATFIXME 'is an alias of Range#include?', exception: SpecFailedException do
      Range.instance_method(:member?).should == Range.instance_method(:include?)
    end
  end
end
