require_relative 'spec_helper'

describe "ENV.each" do
  it "is an alias of ENV.each_pair" do
    NATFIXME 'is an alias of ENV.each_pair', exception: SpecFailedException do
      ENV.method(:each).should == ENV.method(:each_pair)
    end
  end
end
