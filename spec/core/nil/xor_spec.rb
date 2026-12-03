require_relative '../../spec_helper'

describe "NilClass#^" do
  it "is an alias of NilClass#|" do
    NATFIXME 'is an alias of NilClass#|', exception: SpecFailedException do
      nil.method(:^).should == nil.method(:|)
    end
  end
end
