require_relative '../spec_helper'

module RefinementTest
  module Operators
    refine Integer do
      def +(other)
        [:refined, super]
      end
    end
  end

  module Client
    EARLY_BLOCK = -> { 1 + 2 }

    def self.before
      1 + 2
    end

    using Operators

    def self.after
      1 + 2
    end
  end
end

describe 'Refinement dispatch' do
  it 'keeps optimized integer sends local to the activation after GC' do
    GC.start
    3.times do
      RefinementTest::Client.before.should == 3
      RefinementTest::Client.after.should == [:refined, 3]
      RefinementTest::Client::EARLY_BLOCK.call.should == [:refined, 3]
      (1 + 2).should == 3
    end
  end
end
