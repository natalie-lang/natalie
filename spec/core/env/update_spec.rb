require_relative '../../spec_helper'

describe "ENV.update" do
  it "is an alias of ENV.merge!" do
    NATFIXME 'is an alias of ENV.merge!', exception: SpecFailedException do
      ENV.method(:update).should == ENV.method(:merge!)
    end
  end
end
