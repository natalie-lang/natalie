require_relative '../../../spec_helper'
require_relative 'fixtures/classes'
require_relative '../../enumerable/shared/value_packing'

ruby_version_is "4.1" do
  describe "Enumerator::Lazy#tap_each" do
    describe "value packing of source yields" do
      before :each do
        @take = -> e { e.lazy.tap_each {} }
      end
      it_behaves_like :enumerable_value_packing, nil
    end

    before :each do
      @yieldsmixed = EnumeratorLazySpecs::YieldsMixed.new.to_enum.lazy
      @eventsmixed = EnumeratorLazySpecs::EventsMixed.new.to_enum.lazy
      ScratchPad.record []
    end

    after :each do
      ScratchPad.clear
    end

    it "returns a new instance of Enumerator::Lazy" do
      ret = @yieldsmixed.tap_each {}
      ret.should.instance_of?(Enumerator::Lazy)
      ret.should_not.equal?(@yieldsmixed)
    end

    it "sets #size to nil" do
      Enumerator::Lazy.new(Object.new, 100) {}.tap_each {}.size.should == nil
    end

    it "calls the block with each element and ignores its return value" do
      (1..3).lazy.tap_each { |v| ScratchPad << v; v * 10 }.to_a.should == [1, 2, 3]
      ScratchPad.recorded.should == [1, 2, 3]
    end

    it "passes elements through when the block returns nil or false" do
      (1..3).lazy.tap_each { nil }.tap_each { false }.to_a.should == [1, 2, 3]
    end

    it "passes the same object to the block and to the next step" do
      obj = Object.new
      result = [obj].lazy.tap_each { |v| ScratchPad << v }.first
      ScratchPad.recorded.first.should.equal?(obj)
      result.should.equal?(obj)
    end

    it "does not call the block until the enumerator is evaluated" do
      enum = (1..3).lazy.tap_each { |v| ScratchPad << v }
      ScratchPad.recorded.should == []
      enum.next
      ScratchPad.recorded.should == [1]
    end

    it "calls the block only for the elements that reach it" do
      (1..Float::INFINITY).lazy.select(&:even?).tap_each { |v| ScratchPad << v }.first(3).should == [2, 4, 6]
      ScratchPad.recorded.should == [2, 4, 6]
    end

    it "calls the block for elements that are rejected later in the chain" do
      (1..Float::INFINITY).lazy.tap_each { |v| ScratchPad << v }.select(&:even?).first(2).should == [2, 4]
      ScratchPad.recorded.should == [1, 2, 3, 4]
    end

    it "stops after the specified times when evaluated by Enumerable#first" do
      @eventsmixed.tap_each {}.first(1).should == [0]
      ScratchPad.recorded.should == [:before_yield]
    end

    it "calls the block with a gathered array when yield with multiple arguments" do
      yields = []
      @yieldsmixed.tap_each { |v| yields << v }.force
      yields.should == EnumeratorLazySpecs::YieldsMixed.gathered_yields
    end

    it "calls the block again on each evaluation" do
      enum = (1..2).lazy.tap_each { |v| ScratchPad << v }
      enum.to_a
      enum.to_a
      ScratchPad.recorded.should == [1, 2, 1, 2]
    end

    it "propagates an exception raised in the block" do
      enum = (1..3).lazy.tap_each { |v| ScratchPad << v; raise "oops" if v == 2 }
      -> { enum.to_a }.should.raise(RuntimeError, "oops")
      ScratchPad.recorded.should == [1, 2]
    end

    it "raises an ArgumentError when not given a block" do
      -> { @yieldsmixed.tap_each }.should.raise(ArgumentError)
    end
  end
end
