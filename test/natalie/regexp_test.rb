require_relative '../spec_helper'

describe 'regexp' do
  describe 'regexp match scopes' do
    it 'shares match state with a block defined before the match' do
      helper = Object.new
      def helper.invoke(block)
        /caller/.match('caller')
        observed = block.call
        [observed, Regexp.last_match(0)]
      end
      closure =
        lambda do
          previous = Regexp.last_match(0)
          /updated/.match('updated')
          previous
        end
      /outer/.match('outer')
      result = helper.invoke(closure)
      outer = Regexp.last_match(0)
      result.should == %w[outer caller]
      outer.should == 'updated'
    end

    it 'preserves the match scope when a closure outlives its defining method' do
      factory = Object.new
      def factory.make
        /closed/.match('closed')
        lambda do
          previous = Regexp.last_match(0)
          /updated/.match('updated')
          previous
        end
      end
      closure = factory.make
      GC.start
      closure.call.should == 'closed'
      closure.call.should == 'updated'
    end

    it 'keeps matches separate in a fiber or thread calling the same closure' do
      reader = -> { Regexp.last_match(0) }
      /parent/.match('parent')
      fiber =
        Fiber.new do
          first = reader.call
          /fiber/.match('fiber')
          Fiber.yield first
          reader.call
        end
      fiber.resume.should be_nil
      GC.start
      fiber.resume.should == 'fiber'
      result =
        Thread
          .new do
            first = reader.call
            /thread/.match('thread')
            [first, reader.call]
          end
          .value
      parent = reader.call
      result.should == [nil, 'thread']
      parent.should == 'parent'
    end
  end

  describe 'regexp queries' do
    it 'looks up one last-match capture by name or index' do
      /(?<first>a)(?<second>b)/ =~ 'ab'
      Regexp.last_match(:first).should == 'a'
      Regexp.last_match(-1).should == 'b'
      Regexp.last_match(3).should be_nil
      error =
        begin
          Regexp.last_match(0..1)
        rescue TypeError => raised
          raised
        end
      error.should be_an_instance_of(TypeError)
    end
  end

  describe 'regexp initialization' do
    it 'copies the compiled encoding and flags' do
      original = /abc/e
      copied = Regexp.new(original)
      copied.should == original
      copied.encoding.should == Encoding::EUC_JP
      copied.options.should == original.options
      original.dup.encoding.should == Encoding::EUC_JP
    end

    it 'keeps multibyte matches intact after copying an unfixed regexp' do
      original = /./
      Regexp.new(original).match('é')[0].should == 'é'
      original.dup.match('é')[0].should == 'é'
    end

    it 'ignores unknown integer bits and rejects overflowing or NUL-containing flags' do
      Regexp.new('a', 256 | Regexp::IGNORECASE).options.should == Regexp::IGNORECASE
      -> { Regexp.new('a', 1 << 31) }.should raise_error(RangeError, /too big/)
      -> { Regexp.new('a', "i\0x") }.should raise_error(ArgumentError, 'string contains null byte')
    end

    it 'checks the receiver again after coercion freezes it' do
      regexp = Regexp.allocate
      source = Object.new
      source.define_singleton_method(:to_str) do
        regexp.freeze
        'abc'
      end
      -> { regexp.send(:initialize, source) }.should raise_error(FrozenError)
      -> { regexp.source }.should raise_error(TypeError, 'uninitialized Regexp')
    end
  end

  describe 'regexp source encoding' do
    it 'reports the compiled encoding on source copies' do
      original = /abc/e
      original.source.encoding.should == Encoding::EUC_JP
      Regexp.new(original).source.encoding.should == Encoding::EUC_JP
      Regexp.new('abc'.b).source.encoding.should == Encoding::US_ASCII
    end

    it 'reports binary encoding and no fixed flag for an uninitialized regexp' do
      regexp = Regexp.allocate
      regexp.encoding.should == Encoding::BINARY
      regexp.fixed_encoding?.should == false
    end
  end

  describe 'regexp union and conversion' do
    it 'preserves empty alternatives at the start and end' do
      union = Regexp.union('', 'a', '')
      union.source.should == '|a|'
      union.match?('').should == true
      ruby_version_is ''...'4.1' do
        Regexp.union.frozen?.should == false
      end
      ruby_version_is '4.1' do
        Regexp.union.should.frozen?
        union.should.frozen?
      end
    end

    it 'uses implicit array conversion and falls back to strings after a nil regexp conversion' do
      alternative = Object.new
      def alternative.to_regexp = nil
      def alternative.to_str
        GC.start
        'a.b'
      end
      wrapper = Object.new
      wrapper.define_singleton_method(:to_ary) { ['c', alternative] }

      Regexp.try_convert(alternative).should be_nil
      Regexp.union(wrapper).source.should == 'c|a\.b'
      regexp = /a/
      Regexp.union([regexp]).should equal(regexp)
    end

    it 'encodes the separator to match ASCII-incompatible alternatives' do
      a = 'a'.encode('UTF-16LE')
      b = 'b'.encode('UTF-16LE')
      union = Regexp.union(a, b)
      union.source.should == 'a|b'.encode('UTF-16LE')
      union.match?(b).should == true
    end
  end

  describe 'regexp match operators' do
    it 'clears the caller match when case equality cannot convert the operand' do
      missing = Object.new
      def missing.to_str = nil
      /previous/.match('previous')
      matches = /x/ === missing
      previous = Regexp.last_match

      matches.should == false
      previous.should be_nil
      (Regexp.allocate === missing).should == false
    end

    it 'preserves the caller match when case equality conversion raises' do
      invalid = Object.new
      def invalid.to_str = raise('conversion')
      /previous/.match('previous')
      failure =
        begin
          /x/ === invalid
        rescue RuntimeError => error
          error
        end
      previous = Regexp.last_match

      failure.message.should == 'conversion'
      previous[0].should == 'previous'
    end

    it 'uses character offsets for =~ and matches the last line directly for ~' do
      regexp = Class.new(Regexp).new('x')
      index = regexp =~ 'éx'
      index.should == 1
      def regexp.=~(_input) = :override
      $_ = 'éx'
      last_line_index = ~regexp
      matched = Regexp.last_match
      last_line_index.should == 1
      matched[0].should == 'x'

      $_ = :x
      last_line_index = ~regexp
      matched = Regexp.last_match
      last_line_index.should be_nil
      matched.should be_nil
    end
  end

  describe 'regexp equality and hashing' do
    it 'compares fixed encodings and ignores the no-encoding option when the encoding is the same' do
      utf8 = /abc/u
      euc_jp = /abc/e
      utf8.should_not == euc_jp
      utf8.eql?(euc_jp).should == false
      utf8.hash.should == euc_jp.hash
      /abc/n.should == /abc/
      /abc/n.hash.should == /abc/.hash
    end

    it 'checks initialization only when comparing distinct regexps' do
      regexp = Regexp.allocate
      regexp.eql?(regexp).should == true
      regexp.eql?(nil).should == false
      -> { regexp.eql?(/abc/) }.should raise_error(TypeError, 'uninitialized Regexp')
      -> { /abc/.eql?(regexp) }.should raise_error(TypeError, 'uninitialized Regexp')
      -> { regexp.hash }.should raise_error(TypeError, 'uninitialized Regexp')
    end
  end

  describe 'regexp string rendering' do
    it 'quotes extended-mode metacharacters and converts objects to strings' do
      source = Object.new
      def source.to_str = "a|b#c\v"

      quoted = Regexp.quote(source)
      quoted.should == 'a\|b\#c\v'
      Regexp.new("\\A#{quoted}\\z", Regexp::EXTENDED).match?(source.to_str).should == true
      Regexp.quote('a.b'.encode('UTF-16LE')).should == 'a\.b'.encode('UTF-16LE')
    end

    it 'quotes raw bytes and retains the encoding for dummy encodings' do
      input = 'a.bK'.dup.force_encoding('IBM037')
      quoted = Regexp.quote(input)
      quoted.bytes.should == 'a\.bK'.bytes
      quoted.encoding.should == input.encoding
    end

    it 'normalizes options without mistaking escaped or commented parentheses for a group boundary' do
      Regexp.new('(?i)(?x)a').to_s.should == '(?ix-m:a)'
      Regexp.new('(?i:\))').to_s.should == '(?i-mx:\))'
      Regexp.new("(?x:a # )\nb)").to_s.should == "(?x-mi:a # )\nb)"
      Regexp.new('(?i:a)|(?m:b)').to_s.should == '(?-mix:(?i:a)|(?m:b))'
    end

    it 'escapes control bytes and uses the regexp encoding' do
      regexp = Regexp.new("a\0b")
      regexp.inspect.should == '/a\x00b/'
      regexp.to_s.should == '(?-mix:a\x00b)'
      regexp.inspect.encoding.should == Encoding::US_ASCII
      regexp.to_s.encoding.should == Encoding::US_ASCII
      /é/.inspect.encoding.should == Encoding::UTF_8
    end
  end

  describe 'named capture metadata' do
    it 'labels duplicate names and unmatched groups in MatchData inspection' do
      matched = /(?<same>a)(?<optional>b)?(?<same>c)/.match('ac')
      matched.inspect.should == '#<MatchData "ac" same:"a" optional:nil same:"c">'
    end

    it 'returns names and group indices in capture order with their expected encodings' do
      regexp = /(?<é>a)(?<z>b)(?<é>c)(?<a>d)/
      names = regexp.names
      names.should == %w[é z a]
      names.map(&:encoding).should == [Encoding::UTF_8] * 3
      names.first.replace('changed')

      groups = regexp.named_captures
      groups.keys.should == ['é'.b, 'z'.b, 'a'.b]
      groups.keys.map(&:encoding).should == [Encoding::BINARY] * 3
      groups.values.should == [[1, 3], [2], [4]]
      groups.values.first.clear
      GC.start
      regexp.names.should == %w[é z a]
      regexp.named_captures.values.should == [[1, 3], [2], [4]]
    end

    it 'rejects capture metadata requests on an uninitialized regexp' do
      regexp = Regexp.allocate
      -> { regexp.names }.should raise_error(TypeError, 'uninitialized Regexp')
      -> { regexp.named_captures }.should raise_error(TypeError, 'uninitialized Regexp')
    end
  end

  describe 'compiled regexp storage' do
    it 'retains the original pattern after the input and returned source are changed' do
      source = +'aé'
      regexp = Regexp.new(source)
      digest = regexp.hash
      source.replace('changed')
      regexp.source.replace('also changed')
      GC.start
      regexp.source.should == 'aé'
      regexp.hash.should == digest
      regexp.match('aé')[0].should == 'aé'
      regexp.match('changed').should be_nil
    end

    it 'leaves a failed regexp uninitialized so it can be retried' do
      regexp = Regexp.allocate
      -> { regexp.send(:initialize, '(') }.should raise_error(RegexpError)
      -> { regexp.match('x') }.should raise_error(TypeError, 'uninitialized Regexp')
      regexp.send(:initialize, 'x')
      regexp.source.should == 'x'
      -> { Regexp.new(Regexp.allocate) }.should raise_error(TypeError, 'uninitialized Regexp')
    end

    it 'preserves an initialization completed during pattern coercion' do
      regexp = Regexp.allocate
      argument = Object.new
      argument.define_singleton_method(:to_str) do
        regexp.send(:initialize, 'x')
        'y'
      end
      initialize_regexp = -> { regexp.send(:initialize, argument) }
      ruby_version_is ''...'4.1' do
        initialize_regexp.should raise_error(TypeError, 'already initialized regexp')
      end
      ruby_version_is '4.1' do
        initialize_regexp.should raise_error(FrozenError)
      end
      regexp.source.should == 'x'
    end
  end

  describe 'match inspection' do
    it 'labels each capture when a name is repeated or a capture is unmatched' do
      matched = /(?<word>x)(?<word>y)?(?<tail>z)?/.match('x')
      GC.start
      matched.inspect.should == '#<MatchData "x" word:"x" word:nil tail:nil>'
      /(?<é>é)/.match('é').inspect.should == '#<MatchData "é" é:"é">'
    end
  end

  describe 'match equality and hashing' do
    it 'distinguishes match positions and uses equal matches as the same hash key' do
      first = /x/.match('xx')
      last = /x/.match('xx', 1)
      first.should_not == last
      first.eql?(last).should == false

      duplicate = first.dup
      duplicate.hash.should == first.hash
      equivalent = /x/n.match('xx'.b)
      equivalent.eql?(first).should == true
      equivalent.hash.should == first.hash
      entries = { first => :first, last => :last }
      entries[duplicate].should == :first
      entries[equivalent].should == :first
      entries[last].should == :last
      entries.size.should == 2
    end

    it 'compares capture participation even when the full match spans agree' do
      regexp = /\G(?<at_cursor>x)|(?<later>x)/
      first = regexp.match('ax')
      last = regexp.match('ax', 1)
      first.offset(0).should == last.offset(0)
      first.captures.should == [nil, 'x']
      last.captures.should == ['x', nil]
      first.should_not == last
    end
  end

  describe 'named capture hashes' do
    it 'keeps the last participating capture and nil entries with either key type' do
      matched = /(?<é>first)(?<é>second)?(?<missing>x)?/.match('first')
      GC.start
      matched.named_captures.should == { 'é' => 'first', 'missing' => nil }
      matched.named_captures(symbolize_names: true).should == { é: 'first', missing: nil }
      matched.deconstruct_keys(nil).should == { é: 'first', missing: nil }
      matched.deconstruct_keys(%i[missing é]).keys.should == %i[missing é]
    end

    it 'stops at an unknown key even if a later key would have the wrong type' do
      matched = /(?<a>a)(?<b>b)(?<c>c)/.match('abc')
      matched.deconstruct_keys([:a, :unknown, 'c']).should == { a: 'a' }
      matched.deconstruct_keys(%i[a a a a]).should == {}
    end
  end

  describe 'capture extraction' do
    it 'coerces integer keys and counts characters in the capture span' do
      matched = /(?<hit>🙂é)(?<empty>)(?<missing>z)?/.match('ø🙂é')
      key = Object.new
      key.define_singleton_method(:to_int) do
        GC.start
        1
      end
      matched.match(key).should == '🙂é'
      matched.match_length(key).should == 2
      matched.match_length(:empty).should == 0
      matched.match_length(:missing).should be_nil
      %i[match match_length].each do |method|
        -> { matched.public_send(method, -1) }.should raise_error(IndexError, 'index -1 out of matches')
        -> { matched.public_send(method, :other) }.should raise_error(
                     IndexError,
                     'undefined group name reference: other',
                   )
      end
    end

    it 'copies the bytes before and after the match from the subject snapshot' do
      subject = +"ø\0é🙂"
      matched = /é/.match(subject)
      subject.replace('changed')
      GC.start
      matched.pre_match.should == "ø\0"
      matched.post_match.should == '🙂'
      matched.pre_match.clear
      matched.post_match.clear
      matched.string.should == "ø\0é🙂"
      /\A/.match('é').pre_match.should == ''
      /\z/.match('é').post_match.should == ''
    end
  end

  describe 'match storage' do
    it 'traces a frozen subject and regexp through an independent duplicate' do
      subject = +'øéa'
      original = Regexp.new('(?<hit>é)(?<tail>a)').match(subject)
      duplicate = original.dup
      duplicate.string.should equal(original.string)
      duplicate.string.frozen?.should == true
      subject.replace('changed')
      original = nil
      $~ = nil
      GC.start
      duplicate.string.should == 'øéa'
      duplicate.regexp.source.should == '(?<hit>é)(?<tail>a)'
      duplicate[:hit].should == 'é'
      duplicate.byteoffset(:tail).should == [4, 5]
    end

    it 'preserves the frozen match subject when slice! edits the receiver' do
      subject = +'øéa'
      subject.slice!(/é/).should == 'é'
      subject.should == 'øa'
      $~.string.should == 'øéa'
      $~.string.frozen?.should == true
    end
  end

  describe 'capture offsets' do
    it 'uses the same bounds and name errors for each offset method' do
      matched = /(?<hit>é)/.match('øé')
      %i[begin end offset byteoffset].each do |method|
        -> { matched.public_send(method, 9) }.should raise_error(IndexError, 'index 9 out of matches')
        -> { matched.public_send(method, -1) }.should raise_error(IndexError, 'index -1 out of matches')
        -> { matched.public_send(method, :other) }.should raise_error(
                     IndexError,
                     'undefined group name reference: other',
                   )
        -> { matched.public_send(method, 1 << 40) }.should raise_error(RangeError)
      end
    end

    it 'returns byte and character spans after coercion runs the collector' do
      matched = /(?<hit>🙂é)(?<missing>z)?/.match('ø🙂é')
      key = Object.new
      key.define_singleton_method(:to_int) do
        GC.start
        1
      end
      matched.offset(key).should == [1, 3]
      matched.byteoffset(key).should == [2, 8]
      matched.byteoffset(:missing).should == [nil, nil]
      matched.end(:missing).should be_nil
    end
  end

  describe 'capture slices' do
    it 'keeps unmatched groups inside a slice and allows the full match at its negative start' do
      matched = /(é)(x)?(a)(z)?/.match('éa')
      matched[1, 4].should == ['é', nil, 'a', nil]
      matched[2, 3].should == [nil, 'a', nil]
      matched[-matched.size].should be_nil
      matched[-matched.size, 2].should == %w[éa é]
      matched[-matched.size..2].should == ['éa', 'é', nil]
      matched[8..9].should be_nil
      matched.values_at(8..9).should == [nil, nil]
    end

    it 'keeps captured text alive when a slice index is coerced' do
      string = +'éa'
      matched = /(é)(a)/.match(string)
      index = Object.new
      index.define_singleton_method(:to_int) do
        GC.start
        string.replace('other')
        1
      end
      matched[index, 1 << 40].should == %w[é a]
      matched.to_a.should == %w[éa é a]
      -> { matched[1 << 40] }.should raise_error(RangeError)
    end
  end

  describe 'capture values_at' do
    it 'coerces range endpoints and computes padding without calling Range#size' do
      endpoint =
        Class.new do
          def initialize(index)
            @index = index
          end

          def <=>(other)
            0
          end

          def to_int
            GC.start
            @index
          end
        end
      range =
        Class.new(Range) do
          def size
            raise 'unexpected Range#size'
          end
        end
      matched = /(é)(x)?(a)/.match('éa')
      matched.values_at(1, range.new(endpoint.new(-2), endpoint.new(5)), ..0).should == ['é', nil, 'a', nil, nil, 'éa']
    end

    it 'rejects ranges whose coerced start falls before the first capture' do
      endpoint = Object.new
      endpoint.define_singleton_method(:<=>) { |_| 0 }
      endpoint.define_singleton_method(:to_int) { -5 }
      matched = /(é)(x)?(a)/.match('éa')
      -> { matched.values_at(Range.new(endpoint, 0)) }.should raise_error(RangeError)
      -> { matched.values_at(1, 0...(1 << 62)) }.should raise_error(IndexError, 'index 4611686018427387905 too big')
    end
  end

  describe 'checked matching' do
    it 'coerces the position before the subject and keeps predicate match state' do
      events = []
      position = Object.new
      position.define_singleton_method(:to_int) do
        events << :position
        1
      end
      subject = Object.new
      subject.define_singleton_method(:to_str) do
        events << :subject
        GC.start
        'éa'
      end
      /old/.match('old')
      /\Ga/.match?(subject, position).should == true
      $~[0].should == 'old'
      /\Ga/.match(subject, position).begin(0).should == 1
      $~[0].should == 'a'
      events.should == %i[position subject position subject]
    end

    it 'propagates a non-local exit from the block with its match intact' do
      ensured = false
      result =
        catch(:done) do
          /é/.match('aé') do |match|
            begin
              GC.start
              throw :done, match
            ensure
              ensured = true
            end
          end
        end
      result[0].should == 'é'
      $~.should equal(result)
      ensured.should == true
    end

    it 'coerces an explicit position even for a nil subject' do
      -> { /./.match(nil, Object.new) }.should raise_error(TypeError)
      -> { /./.match?(nil, Object.new) }.should raise_error(TypeError)
    end
  end

  it 'can be created with syntax' do
    r = /foo/
    r.should be_kind_of(Regexp)
    r = /foo/ixm
    r.should be_kind_of(Regexp)
    r.inspect.should == '/foo/mix'
  end

  it 'can be created dynamically' do
    r = /foo #{1 + 1}/
    r.should be_kind_of(Regexp)
    r.inspect.should == '/foo 2/'
  end

  it 'can handle the # character with or without string interpolation' do
    /\#foo/.should =~ '#foo'
    /#foo/.should =~ '#foo'
    /#{$1}/.should =~ '#$1'
    @bar = 'x'
    /#{@bar}/.should =~ 'x'
    /\#@bar/.should =~ '#@bar'
  end

  it 'can handle bracketed unicode escape sequences' do
    /\n/.source.should == '\n'
    /\u0000/.source.should == '\u0000'
    /\u1234/.source.should == '\u1234'
    /\x20/.source.should == '\x20'

    r = /\u{1}/
    r.source.should == '\u{1}'
    r.should =~ "\u{1}"
    r = /\u{1F}/
    r.source.should == '\u{1F}'
    r.should =~ "\u{1F}"
    r = /\u{1fa}/
    r.source.should == '\u{1fa}'
    r.should =~ "\u{1fa}"
    r = /\u{aEaD}/
    r.source.should == '\u{aEaD}'
    r.should =~ "\u{aEaD}"
    r = /\u{f2345}/
    r.source.should == '\u{f2345}'
    r.should =~ "\u{f2345}"
    r = /\u{10FFFF}/
    r.source.should == '\u{10FFFF}'
    r.should =~ "\u{10FFFF}"

    /^\u{1F90F  1F3FC}$/.should =~ [240, 159, 164, 143, 240, 159, 143, 188].pack('C*').force_encoding(Encoding::UTF_8)

    -> { eval('/\u{1111111}/') }.should raise_error(SyntaxError)
    -> { eval('/\u{}/') }.should raise_error(SyntaxError)
    -> { eval('/\u{111111}/') }.should raise_error(SyntaxError)
  end

  it 'uses the right onigmo encoding' do
    pattern = Regexp.new('木'.encode('EUC-JP'), Regexp::FIXEDENCODING)
    pattern.encoding.should == Encoding::EUC_JP
  end

  it 'can embed regexp that ignores multiline and comments' do
    r1 = /
    foo
    /x
    r1.should =~ 'foo'

    r2 = /\A#{r1}\z/
    r2.should =~ 'foo'
  end

  describe '.new' do
    it 'can be created with a string or another regexp' do
      r1 = Regexp.new('foo.*bar')
      r1.should be_kind_of(Regexp)
      r2 = Regexp.new(r1)
      r2.should be_kind_of(Regexp)
      r1.should == r2
    end

    it 'automatically applies FIXEDENCODING flag' do
      r = Regexp.new('\x80', Regexp::NOENCODING)
      r.options.should == Regexp::FIXEDENCODING | Regexp::NOENCODING
      r.to_s.should == '(?-mix:\x80)'

      r = Regexp.new('\u1234', 0)
      r.options.should == Regexp::FIXEDENCODING
    end

    it 'distinguishes ASCII escapes from binary bytes in no-encoding patterns' do
      ascii = Regexp.new('\x41\u0042', Regexp::NOENCODING)
      ascii.source.encoding.should == Encoding::US_ASCII
      ascii.encoding.should == Encoding::US_ASCII
      ascii.options.should == Regexp::NOENCODING
      ascii.match?('AB').should == true

      binary = Regexp.new('\xFF', Regexp::NOENCODING)
      binary.source.encoding.should == Encoding::BINARY
      binary.encoding.should == Encoding::BINARY
      binary.options.should == (Regexp::FIXEDENCODING | Regexp::NOENCODING)
      binary.match?("\xff".b).should == true
      Regexp.new(binary).source.encoding.should == Encoding::BINARY
    end

    it 'rejects Unicode characters in no-encoding patterns unless the input is binary' do
      -> { Regexp.new('é', Regexp::NOENCODING) }.should raise_error(RegexpError, /non ASCII character/)
      -> { Regexp.new('\u{e9}', Regexp::NOENCODING) }.should raise_error(RegexpError, /incompatible character encoding/)
      Regexp.new('é'.b, Regexp::NOENCODING).source.encoding.should == Encoding::BINARY
    end

    it 'recognizes character properties' do
      Regexp.new("\\p{L}").should be_an_instance_of(Regexp)
      Regexp.new("\\p{Arabic}").should be_an_instance_of(Regexp)
      Regexp.new("\\p{ Arabic }").should be_an_instance_of(Regexp)
    end

    it 'matches braced Unicode escapes as literal codepoints' do
      regexp = Regexp.new('\A\u{ 20 23 2e }\z', Regexp::EXTENDED)
      regexp.match?(' #.').should == true
      regexp.match?(' #a').should == false
      Regexp.new('[\u{5d 2d}]').match?(']').should == true
      Regexp.new('\u{0}').match?("\0").should == true
      Regexp.new("\\u{41\t10348}").match?("A\u{10348}").should == true
    end

    it 'rejects invalid codepoints in braced Unicode escapes' do
      ['\u{d800}', '\u{110000}', '\u{0000001}'].each do |pattern|
        -> { Regexp.new(pattern) }.should raise_error(RegexpError, /invalid Unicode range/)
      end
      -> { Regexp.new('\u{ }') }.should raise_error(RegexpError, /invalid Unicode list/)
    end

    it 'raises a RegexpError for bad character properties' do
      -> { Regexp.new('\p{}') }.should raise_error(RegexpError)
      -> { Regexp.new('\p{zzz}') }.should raise_error(RegexpError)
      -> { Regexp.new('\p{') }.should raise_error(RegexpError)
      -> { Regexp.new('\p{ ') }.should raise_error(RegexpError)
    end
  end

  describe '#==' do
    it 'returns true if the regexp source is the same' do
      /foo/.should == /foo/
    end

    it 'returns false if the regexp source is different' do
      /foo/.should != /food/
    end
  end

  describe '#inspect' do
    it 'returns a string representation' do
      r = /foo/
      r.inspect.should == '/foo/'
    end

    it 'does not escape tabs or newlines' do
      str = "\n\tfoo\n"
      r = Regexp.new(str, Regexp::EXTENDED)
      r.inspect.should == "/#{str}/x"
    end
  end

  describe '#to_s' do
    it 'does not escape tabs or newlines' do
      str = "\n\tfoo\n"
      r = Regexp.new(str, Regexp::EXTENDED)
      r.to_s.should == "(?x-mi:#{str})"
    end
  end

  describe '#match' do
    it 'works' do
      match = /foo/.match('foo')
      match.should be_kind_of(MatchData)
      match[0].should == 'foo'
    end

    it 'accepts a start argument' do
      match = /foo/.match('😊😊foo bar foo', 4)
      match.should be_kind_of(MatchData)
      match.begin(0).should == 10

      match = /foo/.match('foo bar foo😊', -4)
      match.should be_kind_of(MatchData)
      match.begin(0).should == 8
    end
  end

  describe '#match on String' do
    it 'works' do
      match = 'foo'.match(/foo/)
      match.should be_kind_of(MatchData)
      match[0].should == 'foo'
    end

    it 'accepts a start argument' do
      match = '😊😊foo bar foo'.match(/foo/, 4)
      match.should be_kind_of(MatchData)
      match.begin(0).should == 10

      match = 'foo bar foo😊'.match(/foo/, -4)
      match.should be_kind_of(MatchData)
      match.begin(0).should == 8
    end
  end

  describe '=~' do
    it 'return an integer for match' do
      result = /foo/ =~ 'foo'
      result.should == 0
      result = /bar/ =~ 'foo bar'
      result.should == 4
    end

    it 'return nil for no match' do
      result = /foo/ =~ 'bar'
      result.should == nil
    end

    it 'works with symbols' do
      result = /foo/ =~ :foo
      result.should == 0
    end
  end

  describe '===' do
    it 'works with strings' do
      result = /foo/ === 'foo'
      result.should == true
    end

    it 'works with symbols' do
      result = /foo/ === :foo
      result.should == true
    end
  end

  describe '!~' do
    it 'return a boolean for match' do
      result = /foo/ !~ 'foo'
      result.should == false
      result = /bar/ !~ 'baz'
      result.should == true
    end
  end

  describe '=~ on String' do
    it 'works' do
      result = 'foo' =~ /foo/
      result.should == 0
    end

    it 'works with escaped characters' do
      result = '*name' =~ /^\*(.+)/
      result.should == 0
      result = 'n' =~ /^\*(.+)/
      result.should be_nil
    end
  end

  describe 'magic global variables' do
    it 'clears match data and captures when assigned nil' do
      matched = /(A)(B)/.match('AB')
      $~ = matched
      -> { $~ = 42 }.should raise_error(TypeError)
      $~.should equal(matched)
      $+.should == 'B'

      $~ = nil
      $~.should be_nil
      $&.should be_nil
      $+.should be_nil
      $1.should be_nil
    end

    it 'returns the last participating capture and the surrounding text' do
      'before AB after' =~ /(A)(B)(C)?/
      $+.should == 'B'
      $`.should == 'before '
      $'.should == ' after'
      $&.should == 'AB'

      'AB' =~ /AB/
      $+.should be_nil
    end

    it 'returns the most recent match' do
      'tim' =~ /t(i)(m)/
      $&.should == 'tim'
      $~.to_s.should == 'tim'
      $1.should == 'i'
      $2.should == 'm'
      $3.should == nil
    end

    it 'returns the most recent match from a block' do
      [1].each { [1].each { 'tim' =~ /t(i)(m)/ } }
      [1].each do
        $&.should == 'tim'
        $~.to_s.should == 'tim'
        $1.should == 'i'
        $2.should == 'm'
        $3.should == nil
      end
    end

    it 'does not return the most recent match from a different method' do
      '' =~ /xxx/ # reset match
      def m1
        'tim' =~ /t(i)(m)/
      end
      m1
      $&.should be_nil
      $~.should be_nil
      $1.should be_nil
      $2.should be_nil
      $3.should be_nil

      '' =~ /xxx/ # reset match
      def m2
        'tim' =~ /t(i)(m)/
      end
      def m3
        $&.should be_nil
        $~.should be_nil
        $1.should be_nil
        $2.should be_nil
        $3.should be_nil
      end
      m2
      m3

      'tim' =~ /t(i)(m)/
      [1].each { [1].each { 'tim' =~ /t(i)(m)/ } }
      def m4
        $&.should be_nil
        $~.should be_nil
        $1.should be_nil
        $2.should be_nil
        $3.should be_nil
      end
      m4
    end
  end

  describe '.compile' do
    it 'creates a regexp from a string' do
      r = Regexp.compile('t(i)m+', true)
      r.should == /t(i)m+/i
    end

    it 'creates a regexp from a string with options' do
      r = Regexp.compile('tim', Regexp::EXTENDED | Regexp::IGNORECASE)
      r.should == /tim/ix
    end
  end

  describe '#source' do
    it 'returns the literal representation of the regexp' do
      r = /^foo\n[0-9]+ (bar){1,2}$/
      r.source.should == "^foo\\n[0-9]+ (bar){1,2}$"
    end
  end

  describe '#options' do
    it 'returns the literal representation of the regexp' do
      r = /^foo\n[0-9]+ (bar){1,2}$/ixm
      r.options.should == 7
    end
  end

  describe '#gsub' do
    it 'does not get stuck in a loop if the replacement is larger than the pattern and matches again' do
      'f'.gsub(/f*/, 'ffff').should == 'ffffffff'
    end

    it 'works with zero-width match' do
      "f\nmp".gsub(/^/, 'gi').should == "gif\ngimp"
    end

    it 'works with a null byte' do
      "foo\0bar\0baz".gsub(/\0/, '?').should == 'foo?bar?baz'
    end
  end

  describe '#sub' do
    it 'expands backrefs' do
      'tim'.sub(/t(i)m/, "\\1").should == 'i'
      'tim'.sub(/t(i)m/, "\\9").should == ''
      'tim'.sub(/t(i)m/, "0\\10").should == '0i0'
      'tim'.sub(/t(i)m/, "0\\90").should == '00'
    end

    it 'works with a null byte' do
      "foo\0bar\0baz".sub(/\0/, '?').should == "foo?bar\0baz"
    end
  end

  describe 'named capture' do
    it 'sets variables when there is a match' do
      /(?<name>\w+) is (?'age'\d+) years/ =~ 'Joe is 21 years old'
      name.should == 'Joe'
      age.should == '21'
    end

    it 'works with hyphenated name' do
      m = /(?<name-and-age>\w+ is \d+)/.match('Joe is 21 years old')
      m.named_captures['name-and-age'].should == 'Joe is 21'
    end

    it 'sets variables to nil when there is no match' do
      /(?<name>\w+) is (?'age'\d+) years/ =~ 'Joe is not yet 21 years old'
      name.should == nil
      age.should == nil
    end

    it 'does affect outer scope' do
      name = 'before'
      nil.tap do
        /(?<name>\w+)/ =~ 'Joe'
        name.should == 'Joe'
      end
      name.should == 'Joe'
    end
  end
end

describe 'shared regular expressions' do
  it 'reuses the correct engine for each subject encoding across GC' do
    pattern = Regexp.new('(?<letter>.)a', Regexp::IGNORECASE)
    strings = ['あA', "\xA4\xA2A".dup.force_encoding('EUC-JP'), 'éA', 'bA']
    strings.each { |str| pattern.match(str)[:letter].should == str[0] }
    GC.start
    strings.reverse_each { |str| pattern.match(str)[:letter].should == str[0] }
    pattern.encoding.should == Encoding::US_ASCII
  end

  it 'distinguishes binary bytes from UTF-8 characters on the same regexp' do
    pattern = Regexp.new('.').freeze
    strings = ['é', 'é'.b, 'é'.b, 'é']
    threads = strings.map { |str| Thread.new { pattern.match(str)[0].bytes } }
    threads.map(&:value).should == [[195, 169], [195], [195], [195, 169]]
    GC.start
    pattern.match('é'.b)[0].bytes.should == [195]
    pattern.match('é')[0].should == 'é'
  end

  it 'checks compatibility before using a fixed-encoding regexp' do
    pattern = Regexp.new('.', Regexp::FIXEDENCODING)
    pattern.match('a'.b)[0].should == 'a'
    -> { pattern.match('é'.b) }.should raise_error(Encoding::CompatibilityError)
    pattern.match('é')[0].should == 'é'
  end
end
