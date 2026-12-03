require_relative '../../spec_helper'

describe "Symbol#===" do
  it "is an alias of Symbol#==" do
    NATFIXME 'is an alias of Symbol#==', exception: SpecFailedException do
      Symbol.instance_method(:===).should == Symbol.instance_method(:==)
    end
  end
end
