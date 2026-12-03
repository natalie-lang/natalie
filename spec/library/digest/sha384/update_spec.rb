require_relative '../../../spec_helper'
require 'digest'

describe "Digest::SHA384#update" do
  it "is an alias of Digest::SHA384#<<" do
    NATFIXME 'is an alias of Digest::SHA384#<<', exception: SpecFailedException do
      Digest::SHA384.instance_method(:update).should == Digest::SHA384.instance_method(:<<)
    end
  end
end
