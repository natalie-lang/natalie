# skip-ruby

require_relative '../spec_helper'

describe 'built-in constants' do
  it 'keeps the class of nil when NilClass is rebound' do
    original = Object.send(:remove_const, :NilClass)
    begin
      Object.const_set(:NilClass, String)
      nil.class.should equal(original)
    ensure
      Object.send(:remove_const, :NilClass)
      Object.const_set(:NilClass, original)
    end
  end

  describe 'RUBY_PLATFORM' do
    it 'matches that of the system ruby' do
      RUBY_PLATFORM.should == `ruby -e "print RUBY_PLATFORM"`
    end
  end

  describe 'RUBY_VERSION' do
    it 'returns the version Natalie tries to be compatible with' do
      RUBY_VERSION.should =~ /^4\.\d+\.\d+$/
    end
  end

  describe 'RUBY_ENGINE' do
    it 'returns "natalie"' do
      RUBY_ENGINE.should == 'natalie'
    end
  end
end
