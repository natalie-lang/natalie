require_relative '../../spec_helper'
require 'strscan'

describe "StringScanner#concat" do
  it "is an alias of StringScanner#<<" do
    NATFIXME 'is an alias of StringScanner#<<', exception: SpecFailedException do
      StringScanner.instance_method(:concat).should == StringScanner.instance_method(:<<)
    end
  end
end
