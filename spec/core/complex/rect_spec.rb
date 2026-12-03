require_relative '../../spec_helper'

describe "Complex#rect" do
  it "is an alias of Complex#rectangular" do
    NATFIXME 'is an alias of Complex#rectangular', exception: SpecFailedException do
      Complex.instance_method(:rect).should == Complex.instance_method(:rectangular)
    end
  end
end

describe "Complex.rect" do
  it "is an alias of Complex.rectangular" do
    NATFIXME 'is an alias of Complex.rectangular', exception: SpecFailedException do
      Complex.method(:rect).should == Complex.method(:rectangular)
    end
  end
end
