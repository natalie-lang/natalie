# skip-ruby

require_relative '../spec_helper'

require 'natalie/inline'

describe 'StringObject' do
  it 'checks that the regexp assignment span still fits after coercion' do
    string = String.new('abcd')
    replacement = Object.new
    replacement.define_singleton_method(:to_str) do
      string.replace('a')
      'x'
    end
    -> { string[/cd/] = replacement }.should raise_error(RuntimeError, 'string modified')
    string.should == 'a'
    $~[0].should == 'cd'
  end

  it 'rechecks frozen state after slice! coerces an argument' do
    string = String.new('abc')
    count = Object.new
    count.define_singleton_method(:to_int) do
      string.freeze
      1
    end
    -> { string.slice!(0, count) }.should raise_error(FrozenError)
    string.should == 'abc'
  end

  it 'maps a regexp slice only onto bytes still present after capture coercion' do
    string = String.new('abcdef')
    capture = Object.new
    capture.define_singleton_method(:to_int) do
      string.replace('xy')
      1
    end
    string.slice!(/(bcd)/, capture).should == 'y'
    string.should == 'x'
    $~[0].should == 'bcd'
  end
end
