require_relative '../../../spec_helper'
require 'digest'

describe "Digest::SHA256#update" do
  it "is an alias of Digest::SHA256#<<" do
    NATFIXME 'is an alias of Digest::SHA256#<<', exception: SpecFailedException do
      Digest::SHA256.instance_method(:update).should == Digest::SHA256.instance_method(:<<)
    end
  end
end
