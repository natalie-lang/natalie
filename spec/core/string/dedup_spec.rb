require_relative '../../spec_helper'

describe 'String#dedup' do
  it "is an alias of String#-@" do
    NATFIXME 'is an alias of String#-@', exception: SpecFailedException do
      String.instance_method(:dedup).should == String.instance_method(:-@)
    end
  end
end
