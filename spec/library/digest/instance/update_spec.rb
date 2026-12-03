require_relative '../../../spec_helper'
require 'digest'

describe "Digest::Instance#update" do
  it "is an alias of Digest::Instance#<<" do
    NATFIXME 'is an alias of Digest::Instance#<<', exception: SpecFailedException do
      Digest::Instance.instance_method(:update).should == Digest::Instance.instance_method(:<<)
    end
  end
end
