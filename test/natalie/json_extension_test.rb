# skip-ruby

require_relative '../spec_helper'
require 'json'

describe 'native JSON' do
  it 'loads the upstream parser and generator' do
    JSON::Ext::ParserConfig.instance_method(:parse).arity.should == 1
    JSON::State.method(:generate).arity.should == 3
  end

  it 'embeds an upstream JSON fragment in a generated document' do
    fragment = JSON::Fragment.new('[1,2]')
    JSON.generate({ fragment: fragment }).should == '{"fragment":[1,2]}'
    -> { JSON::Fragment.new(42) }.should raise_error(TypeError)
  end

  it 'honors singleton to_json methods on built-in values' do
    [[1], { a: 1 }, 'original'.dup].each do |value|
      value.define_singleton_method(:to_json) { |*| '"custom"' }
      JSON.generate(value).should == '"custom"'
    end
  end

  it 'invokes the body of an on_load Proc with a singleton call method' do
    callback = ->(value) { value + 1 }
    callback.define_singleton_method(:call) { |*| 99 }
    JSON.parse('1', on_load: callback).should == 2
  end

  it 'configures an as_json Proc with a singleton arity method' do
    callback = ->(_value, _key) { 'custom' }
    callback.define_singleton_method(:arity) { raise 'overridden arity' }
    JSON.generate(Object.new, strict: true, as_json: callback).should == '"custom"'
  end

  it 'uses direct instance variable access for parser errors' do
    JSON::ParserError.define_method(:instance_variable_get) { |*| raise 'overridden getter' }
    JSON::ParserError.define_method(:instance_variable_set) { |*| raise 'overridden setter' }
    -> { JSON.parse('{') }.should raise_error(JSON::ParserError)
    parser = JSON::ResumableParser.new
    parser << '{"key":'
    parser.parse.should == false
  ensure
    JSON::ParserError.remove_method(:instance_variable_get)
    JSON::ParserError.remove_method(:instance_variable_set)
  end

  it 'constructs native generator state despite a singleton new method' do
    JSON::State.define_singleton_method(:new) { |*| :overridden }
    JSON::State.from_state(nil).should be_an_instance_of(JSON::State)
  ensure
    JSON::State.singleton_class.remove_method(:new)
  end

  it 'keeps a spilled parse stack live across Ruby callbacks and collection' do
    source = '[' + Array.new(300, '"live"').join(',') + ',"collect"]'
    callback = ->(value) do
      GC.start if value == 'collect'
      value
    end
    JSON.parse(source, on_load: callback).should == (Array.new(300, 'live') + ['collect'])
  end

  it 'returns the partial value of a document with an empty open container' do
    parser = JSON::ResumableParser.new
    parser << '[1, [2'
    parser.parse.should == false
    parser.partial_value.should == [1, []]
    parser << ']]'
    parser.parse.should == true
    parser.value.should == [1, [2]]
  end

  it 'allocates independent native data when duplicating generator state' do
    state = JSON::State.new(indent: ' ')
    copy = state.dup
    copy.indent = '  '
    GC.start
    state.indent.should == ' '
    copy.indent.should == '  '
  end
end
