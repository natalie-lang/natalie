require_relative '../spec_helper'
require 'json'

describe 'JSON' do
  describe '.parse' do
    it 'parses booleans' do
      JSON.parse('true').should == true
      JSON.parse('false').should == false
    end

    it 'parses null' do
      JSON.parse('null').should == nil
    end

    it 'parses integers' do
      JSON.parse('1234').should == 1234
      JSON.parse('-3000').should == -3000
      JSON.parse('0').should == 0
      JSON.parse('-0').should == 0
      JSON.parse((2**64).to_s).should == 2**64
      JSON.parse((-2**64).to_s).should == -2**64
      -> { JSON.parse('01') }.should raise_error(JSON::ParserError)
      -> { JSON.parse('-01') }.should raise_error(JSON::ParserError)
    end

    it 'parses floats' do
      JSON.parse('1.1').should be_close(1.1, TOLERANCE)
      JSON.parse('1.2e3').should be_close(1200.0, TOLERANCE)
      JSON.parse('123e3').should be_close(123000.0, TOLERANCE)
      JSON.parse('123E3').should be_close(123000.0, TOLERANCE)
      JSON.parse('-123.4').should be_close(-123.4, TOLERANCE)
    end

    it 'parses strings' do
      JSON.parse('""').should == ''
      JSON.parse('"foo"').should == 'foo'
      JSON.parse('"foo\"bar"').should == 'foo"bar'
      JSON.parse('"\u002598"').should == '%98'
      JSON.parse('"\uf600"').should == ''
      JSON.parse('"\uF600"').should == ''
      -> { JSON.parse(%("foo\nbar")) }.should raise_error(JSON::ParserError)
      -> { JSON.parse('"\u00"') }.should raise_error(JSON::ParserError)
    end

    it 'preserves UTF-8 in raw string bodies' do
      result = JSON.parse('"café"')
      result.should == 'café'
      result.encoding.should == Encoding::UTF_8
    end

    ruby_version_is ''...'4.0' do
      it 'parses a string that is invalid according to the spec' do
        JSON.parse('"\y"').should == 'y'
      end
    end

    ruby_version_is '4.0' do
      it 'does not parse a string that is invalid according to the spec' do
        -> { JSON.parse('"\y"') }.should raise_error(JSON::ParserError, /invalid escape character in string: '\\y/)
      end
    end

    it 'parses arrays' do
      JSON.parse('[]').should == []
      JSON.parse('[1]').should == [1]
      JSON.parse('[1,2]').should == [1, 2]
      -> { JSON.parse('[1,]') }.should raise_error(JSON::ParserError)
      -> { JSON.parse('[') }.should raise_error(JSON::ParserError)
    end

    it 'parses objects' do
      JSON.parse('{}').should == {}
      JSON.parse('{"foo":"bar"}').should == { 'foo' => 'bar' }
      JSON.parse('{"1":"foo","2":"bar"}').should == { '1' => 'foo', '2' => 'bar' }
      JSON.parse('{ "1" : "foo" , "2" : "bar" }').should == { '1' => 'foo', '2' => 'bar' }
      JSON.parse(%({\n"foo"\n:\n"bar"\n})).should == { 'foo' => 'bar' }
      -> { JSON.parse('{') }.should raise_error(JSON::ParserError)
      -> { JSON.parse('{1:"foo"}') }.should raise_error(JSON::ParserError)
      -> { JSON.parse('{"foo":}') }.should raise_error(JSON::ParserError)
    end

    it 'raise an error for unknown literals' do
      -> { JSON.parse('stuff') }.should raise_error(JSON::ParserError)
      -> { JSON.parse('truestuff') }.should raise_error(JSON::ParserError)
    end

    it 'parses a complex object' do
      result = JSON.parse(<<-END)
        {
          "Image": {
            "Width":  800,
            "Height": 600,
            "Title":  "View from 15th Floor",
            "Thumbnail": {
              "Url":    "http://www.example.com/image/481989943",
              "Height": 125,
              "Width":  100
            },
            "Animated" : false,
            "IDs": [116, 943, 234, 38793]
          }
        }
      END
      result.should ==
        {
          'Image' => {
            'Width' => 800,
            'Height' => 600,
            'Title' => 'View from 15th Floor',
            'Thumbnail' => {
              'Url' => 'http://www.example.com/image/481989943',
              'Height' => 125,
              'Width' => 100,
            },
            'Animated' => false,
            'IDs' => [116, 943, 234, 38_793],
          },
        }
    end

    context 'with symbolize_names argument' do
      it 'returns symbol keys' do
        JSON.parse('{"foo":"bar"}', symbolize_names: true).should == { foo: 'bar' }
        JSON.parse('{"1":"foo","2":"bar"}', symbolize_names: true).should == { '1': 'foo', '2': 'bar' }
      end
    end
  end

  describe '.generate' do
    it 'generates booleans' do
      JSON.generate(true).should == 'true'
      JSON.generate(false).should == 'false'
    end

    it 'generates null' do
      JSON.generate(nil).should == 'null'
    end

    it 'generates integers' do
      JSON.generate(1234).should == '1234'
      JSON.generate(-3000).should == '-3000'
      JSON.generate(0).should == '0'
      JSON.generate(2**64).should == "#{2**64}"
      JSON.generate(-2**64).should == "-#{2**64}"
    end

    it 'generates floats' do
      JSON.generate(1.1).should == '1.1'
      JSON.generate(1.2e3).should == '1200.0'
      JSON.generate(-123.4).should == '-123.4'
    end

    it 'generates strings' do
      JSON.generate('').should == '""'
      JSON.generate('foo').should == '"foo"'
      JSON.generate(:foo).should == '"foo"'
      JSON.generate('foo"bar').should == '"foo\"bar"'
      JSON.generate(:'foo"bar').should == '"foo\"bar"'
      JSON.generate(:"foo\0bar\n").should == '"foo\u0000bar\\n"'
      JSON.generate('\\').should == '"\\\"'
      JSON.generate("\b").should == '"\\b"'
      JSON.generate("\t").should == '"\\t"'
      JSON.generate("\n").should == '"\\n"'
      JSON.generate("\f").should == '"\\f"'
      JSON.generate("\r").should == '"\\r"'
      JSON.generate("\u0000").should == '"\u0000"'
      JSON.generate("\u001f").should == '"\u001f"'
      JSON.generate("\u0020").should == '" "'
    end

    it 'generates arrays' do
      JSON.generate([]).should == '[]'
      JSON.generate([1]).should == '[1]'
      JSON.generate([1, 2]).should == '[1,2]'
    end

    it 'generates objects' do
      JSON.generate({}).should == '{}'
      JSON.generate({ foo: 'bar' }).should == '{"foo":"bar"}'
      JSON.generate({ 'foo' => 'bar' }).should == '{"foo":"bar"}'
      JSON.generate({ '1' => 'foo', '2' => 'bar' }).should == '{"1":"foo","2":"bar"}'
    end

    it 'observes deletions and replacements during a to_json callback' do
      hash = { first: Object.new, deleted: 2, replaced: 3 }
      hash[:first].define_singleton_method(:to_json) do |*|
        hash.delete(:first)
        hash.delete(:deleted)
        hash[:replaced] = 4
        GC.start
        '1'
      end
      JSON.generate(hash).should == '{"first":1,"replaced":4}'
    end

    it 'rejects new keys during iteration and allows insertion after the callback raises' do
      hash = { first: Object.new, second: 2 }
      hash[:first].define_singleton_method(:to_json) do |*|
        hash[:inserted] = 3
        '1'
      end
      -> { JSON.generate(hash) }.should raise_error(RuntimeError, /can't add a new key into hash during iteration/)
      hash[:inserted] = 3
      hash[:inserted].should == 3
    end

    it 'allows insertion after a to_json callback throws' do
      hash = { first: Object.new }
      hash[:first].define_singleton_method(:to_json) { |*| throw :finished, :callback_result }
      catch(:finished) { JSON.generate(hash) }.should == :callback_result
      hash[:inserted] = 3
      hash[:inserted].should == 3
    end
  end
end

if RUBY_ENGINE == 'natalie'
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
end
