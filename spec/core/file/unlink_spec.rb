require_relative '../../spec_helper'

describe "File.unlink" do
  it "is an alias of File.delete" do
    NATFIXME 'is an alias of File.delete', exception: SpecFailedException do
      File.method(:unlink).should == File.method(:delete)
    end
  end
end
