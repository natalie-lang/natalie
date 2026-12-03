require_relative '../../spec_helper'
require 'matrix'

describe "Matrix#collect" do
  it "is an alias of Matrix#map" do
    NATFIXME 'is an alias of Matrix#map', exception: SpecFailedException do
      Matrix.instance_method(:collect).should == Matrix.instance_method(:map)
    end
  end
end
