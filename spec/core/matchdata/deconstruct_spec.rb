require_relative '../../spec_helper'

describe "MatchData#deconstruct" do
  it "is an alias of MatchData#captures" do
    NATFIXME 'is an alias of MatchData#captures', exception: SpecFailedException do
      MatchData.instance_method(:deconstruct).should == MatchData.instance_method(:captures)
    end
  end
end
