# frozen_string_literal: true

require_relative '../spec_helper'

describe 'Set' do
  describe '#dup' do
    it 'creates an independent mutable copy of a frozen set' do
      original = Set[:first].freeze
      copy = original.dup

      copy.frozen?.should == false
      copy.add(:second)
      original.should == Set[:first]
      copy.should == Set[:first, :second]
    end
  end

  describe '===' do
    it 'tests membership' do
      set = Set[:a, :b, :c]
      (set === :a).should == true
      (set === :e).should == false
    end

    it 'uses hash and eql? for member equality' do
      member = Object.new
      candidate = Object.new
      def member.hash = 42
      def candidate.hash = 42
      def candidate.eql?(other) = hash == other.hash

      (Set[member] === candidate).should == true
    end

    it 'does not compare members with ==' do
      candidate = Object.new
      candidate.should_not_receive(:==)

      (Set['a', 'b', 'c'] === candidate).should == false
    end
  end

  describe 'eql?' do
    it 'should not seet two sets equal if compare_by_identity is different' do
      Set.new([1, 2]).should_not.eql?(Set.new([1, 2]).compare_by_identity)
    end
  end
end
