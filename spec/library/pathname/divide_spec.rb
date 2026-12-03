require_relative '../../spec_helper'
require 'pathname'

describe "Pathname#/" do
  it "is an alias of Pathname#+" do
    NATFIXME 'is an alias of Pathname#+', exception: SpecFailedException do
      Pathname.instance_method(:/).should == Pathname.instance_method(:+)
    end
  end
end
