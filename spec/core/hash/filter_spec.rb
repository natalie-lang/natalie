require_relative '../../spec_helper'

describe "Hash#filter" do
  it "is an alias of Hash#select" do
    NATFIXME 'is an alias of Hash#select', exception: SpecFailedException do
      Hash.instance_method(:filter).should == Hash.instance_method(:select)
    end
  end
end

describe "Hash#filter!" do
  it "is an alias of Hash#select!" do
    NATFIXME 'is an alias of Hash#select!', exception: SpecFailedException do
      Hash.instance_method(:filter!).should == Hash.instance_method(:select!)
    end
  end
end
