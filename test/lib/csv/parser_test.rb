require_relative '../../spec_helper'
require 'csv'

describe 'CSV parsing' do
  it 'parse quoted columns' do
    parser = CSV.new("\"foo\",\"\"\n\"bar\",\"baz\"")
    parser.shift.should == ['foo', '']
    parser.shift.should == %w[bar baz]
    parser.shift.should == nil
  end

  it 'parse line terminators in quoted fields' do
    parser = CSV.new(%Q[a,"multi\nline",b])
    parser.shift.should == ['a', "multi\nline", 'b']
  end

  it 'parse unquoted columns' do
    parser = CSV.new("foo,\nbar,baz")
    parser.shift.should == ['foo', nil]
    parser.shift.should == %w[bar baz]
    parser.shift.should == nil
  end

  it 'ignores end line at the end' do
    parser = CSV.new("foo,\nbar,baz\n")
    parser.shift.should == ['foo', nil]
    parser.shift.should == %w[bar baz]
    parser.shift.should == nil
  end

  it 'raise error if quote in column' do
    parser = CSV.new("foo,\nbar,ba\"z")
    parser.shift.should == ['foo', nil]
    -> { parser.shift }.should raise_error(CSV::MalformedCSVError, 'Illegal quoting in line 2.')

    parser = CSV.new("foo,\nbar,ba\"z", liberal_parsing: true)
    parser.shift.should == ['foo', nil]
    -> { parser.shift }.should_not raise_error(CSV::MalformedCSVError, 'Illegal quoting in line 2.')
  end

  it 'raise error if unclosed quoted column' do
    parser = CSV.new("foo,\n\"bar,baz")
    parser.shift.should == ['foo', nil]
    -> { parser.shift }.should raise_error(CSV::MalformedCSVError, 'Unclosed quoted field in line 2.')
  end

  it 'raise error if value after end quote' do
    parser = CSV.new("foo,\n\"ba\"r,baz")
    parser.shift.should == ['foo', nil]
    -> { parser.shift }.should raise_error(
                 CSV::MalformedCSVError,
                 "Any value after quoted field isn't allowed in line 2.",
               )
  end
end
