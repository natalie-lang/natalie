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

  it 'should be able to append any type with StringObject::append' do
    o = Object.new
    class << o
      __define_method__ :stringobject_append, %i[str val], <<~END
        str.assert_type(env, Object::Type::String, "String");
        str.as_string()->append(val);
        return str;
      END
    end
    o.stringobject_append('foo ', false).should == 'foo false'
    o.stringobject_append('foo ', true).should == 'foo true'
    o.stringobject_append('foo ', nil).should == 'foo nil'
    o.stringobject_append('foo ', :bar).should == 'foo bar'
    o.stringobject_append('foo ', 'bar').should == 'foo bar'
    o.stringobject_append('foo ', 123).should == 'foo 123'
    o.stringobject_append('foo ', 123.4).should == 'foo 123.4'

    # This is the current behaviour, and probably not what we want
    o.stringobject_append('foo ', %w[a b]).should =~ /ArrayObject.*StringObject.*StringObject/m
    o.stringobject_append('foo ', { a: 'x' }).should =~ /HashObject.*SymbolObject.*StringObject/m
    o.stringobject_append('foo ', o).should =~ /^foo <Object 0x/
  end
end
