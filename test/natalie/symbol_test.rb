require_relative '../spec_helper'

describe 'symbol' do
  it 'can be built dynamically' do
    :"foo #{1 + 1}".should == :'foo 2'
  end

  it 'can contain a null character' do
    "foo\0bar".to_sym.to_s.should == "foo\0bar"
  end

  describe '#inspect' do
    it 'quotes global-like names containing a NUL byte or a leading zero' do
      "$\0".to_sym.inspect.should =~ /\A:"\$\\(?:u0000|x00)"\z/
      '$01'.to_sym.inspect.should == ':"$01"'
      :$0.inspect.should == ':$0'
      :$12.inspect.should == ':$12'
    end

    it 'returns a code representation of the symbol' do
      :foo.inspect.should == ':foo'
      :FooBar123.inspect.should == ':FooBar123'
      :foo_bar.inspect.should == ':foo_bar'
      :'foo bar'.inspect.should == ':"foo bar"'
      :"foo\nbar".inspect.should == ":\"foo\\nbar\""
      :foo=.inspect.should == ':foo='
      :foo?.inspect.should == ':foo?'
      :'?foo'.inspect.should == ':"?foo"'
      :foo!.inspect.should == ':foo!'
      :'!foo'.inspect.should == ':"!foo"'
      :'@'.inspect.should == ':"@"'
      :@foo.inspect.should == ':@foo'
      :@@foo.inspect.should == ':@@foo'
      :'foo@'.inspect.should == ':"foo@"'
      :$foo.inspect.should == ':$foo'
      :'foo$'.inspect.should == ':"foo$"'
      :+.inspect.should == ':+'
      :-.inspect.should == ':-'
      :*.inspect.should == ':*'
      :**.inspect.should == ':**'
      :/.inspect.should == ':/'
      :==.inspect.should == ':=='
      :!=.inspect.should == ':!='
      :!.inspect.should == ':!'
      :'='.inspect.should == ':"="'
      :%.inspect.should == ':%'
      :$0.inspect.should == ':$0'
      :[].inspect.should == ':[]'
      :[]=.inspect.should == ':[]='
      :<<.inspect.should == ':<<'
      :<.inspect.should == ':<'
      :>>.inspect.should == ':>>'
      :>.inspect.should == ':>'
      :$?.inspect.should == ':$?'
      :$!.inspect.should == ':$!'
      :$~.inspect.should == ':$~'
      :'$foo!!!bar'.inspect.should == ':"$foo!!!bar"'
      (:&).inspect.should == ':&'
    end
  end

  describe '#name' do
    it 'preserves the encoding of each symbol when the name bytes match' do
      bytes = "\xE9".b
      binary = bytes.to_sym
      latin1 = bytes.dup.force_encoding(Encoding::ISO_8859_1).to_sym
      binary.name.encoding.should == Encoding::BINARY
      latin1.name.encoding.should == Encoding::ISO_8859_1
    end

    it 'retains the frozen name across collection' do
      symbol = :retained_symbol_name_for_gc
      name_id = symbol.name.object_id
      GC.start
      symbol.name.object_id.should == name_id
      symbol.name.should.frozen?
      ruby_version_is '4.1' do
        symbol.to_s.object_id.should == name_id
      end
    end
  end

  describe '#to_s' do
    it 'returns the symbol as a string' do
      :foo.to_s.should == 'foo'
      :'foo bar'.to_s.should == 'foo bar'
      :"foo\nbar".to_s.should == "foo\nbar"
    end
  end

  describe '#to_proc' do
    it 'returns a proc that calls a method on its given argument' do
      :to_i.to_proc.call('2').should == 2
    end

    it 'returns a proc that can be called with multiple arguments' do
      :+.to_proc.call(1, 2).should == 3
    end

    it 'forwards keywords and propagates a nonlocal exit from the caller block' do
      receiver =
        Class
          .new do
            def forward(value:, &block)
              block.call(value)
            end
          end
          .new
      result = catch(:done) { :forward.to_proc.call(receiver, value: 42) { |value| throw :done, value } }
      result.should == 42
    end

    it 'takes a keyword hash as the receiver when it is the only argument' do
      :class.to_proc.call(key: 3).should == Hash
    end

    it 'keeps the captured method name when invoked with a different self' do
      Object.new.instance_exec('42', &:to_i).should == 42
    end
  end

  describe '#start_with?' do
    it 'returns true if the symbol (when converted to a string) starts with the given substring' do
      :tim.start_with?('t').should be_true
      :tim.start_with?('tim').should be_true
      :tim.start_with?('').should be_true
      :tim.start_with?('xxxxx').should be_false
    end
  end

  describe '#[]' do
    it 'uses the frozen name as the regexp match subject' do
      :abc[/a(?<part>b)/, :part].should == 'b'
      $~.string.should.equal?(:abc.name)
    end

    it 'subscripts the symbol as if it were a string' do
      :foo_bar[0..2].should == 'foo'
      :foo_bar[1..-2].should == 'oo_ba'
      :foo_bar[0].should == 'f'
      :foo_bar[-1].should == 'r'
      :n[1..-1].should == ''
    end
  end

  describe '#match and #match?' do
    it 'accepts a string-like pattern and a character offset' do
      pattern = Object.new
      def pattern.to_str
        'b.'
      end
      :abc.match(pattern, 1).to_s.should == 'bc'
      :abc.match(pattern, 2).should be_nil
      :abc.match?('b.', 1).should be_true
      :abc.match?('b.', 2).should be_false
    end

    it 'yields the result of an overridden regexp match' do
      regexp_class =
        Class.new(Regexp) do
          def match(subject, offset, &block)
            [subject, offset, block]
          end
        end
      :abc.match(regexp_class.new('b'), 1) { |result| result }.should == ['abc', 1, nil]
    end

    it 'publishes match globals before yielding and leaves them alone for match?' do
      :abc.match(/(b)/) { |match| [$1, match[0]] }.should == %w[b b]
      :abc.match?(/(a)/).should be_true
      $1.should == 'b'
    end
  end

  describe '#=~' do
    it 'tests a regular expression against the string representation' do
      (:foo =~ /foo/).should == 0
      (:foo =~ /bar/).should be_nil
    end

    it 'passes its frozen name to a reverse matcher' do
      matcher = Object.new
      def matcher.=~(name)
        name
      end
      (:foo =~ matcher).should.equal?(:foo.name)
      (:foo =~ nil).should be_nil
      -> { :foo =~ 'foo' }.should raise_error(TypeError, 'type mismatch: String given')
    end
  end
end
