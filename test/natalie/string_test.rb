# frozen_string_literal: false
# encoding: utf-8

require_relative '../spec_helper'

# MRI 4.0.10 changed the behavior of several String operations when
# coercion or a block modifies the underlying strings.
updated_mri_strings = mri_version_at_least?(4, 0, 10)

describe 'String storage' do
  it 'invalidates the cached character range on byte and encoding changes' do
    text = 'ab'.dup
    text.ascii_only?.should == true
    copy = text.dup
    text.setbyte(0, 0xff)
    text.ascii_only?.should == false
    text.valid_encoding?.should == false
    text.force_encoding(Encoding::BINARY)
    text.valid_encoding?.should == true
    text.ascii_only?.should == false
    text.setbyte(0, 97)
    text.ascii_only?.should == true
    text.force_encoding('UTF-16LE')
    text.ascii_only?.should == false
    copy.ascii_only?.should == true
  end

  it 'preserves bytes and encoding when growing past the inline capacity' do
    string = String.new(capacity: 23, encoding: Encoding::BINARY)
    string << ('a' * 21) << "\0z"
    copy = string.dup

    string.insert(22, '_')
    string.bytes.should == [97] * 21 + [0, 95, 122]
    copy.bytes.should == [97] * 21 + [0, 122]

    string.slice!(20, 3)
    string.should == ('a' * 20) + 'z'
    string.clear << 'again'
    string.should == 'again'
    string.encoding.should == Encoding::BINARY
  end

  it 'keeps a packed short String alive across garbage collection' do
    packed = [('x' * 21) + "\0y"].pack('P23')
    GC.start
    packed.unpack1('P23').should == ('x' * 21) + "\0y"
  end
end

describe 'String succession' do
  it 'advances characters without splitting their encoded bytes' do
    'Ρ'.succ.should == 'Σ'
    'ÿ'.succ.should == 'Ā'
    '９'.encode('UTF-16LE').succ.should == '１０'.encode('UTF-16LE')
    "\u07ff".succ.should == "\u0001\u0080"
  end

  it 'carries across punctuation only within the same alphanumeric class' do
    'x-9'.succ.should == 'x-10'
    'x-Z'.succ.should == 'y-A'
    'x-z9'.succ.should == 'y-a0'
    :'x-9'.succ.should == :'x-10'
  end

  it 'shares encoded succession with String and Symbol ranges' do
    expected = %w[Ω Ϊ Ϋ ά]
    'Ω'.upto('ά').to_a.should == expected
    ('Ω'..'ά').to_a.should == expected
    (:Ω..:ά).to_a.should == expected.map(&:to_sym)

    first = 'Ｙ'.encode('UTF-16LE')
    last = 'Ｚ'.encode('UTF-16LE')
    (first..last).to_a.should == [first, last]
  end

  it 'stops after yielding an empty string' do
    ''.upto('a').to_a.should == ['']
    (''..'a').to_a.should == ['']
  end
end

describe 'String range iteration' do
  it 'uses decimal ordering, preserves padding, and handles numbers wider than a machine integer' do
    '008'.upto('11').to_a.should == %w[008 009 010 011]
    ('8'...'11').to_a.should == %w[8 9 10]
    (:'008'..:'11').to_a.should == %i[008 009 010 011]
    ('8'..'11').include?('10').should == true
    ('8'..'11').include?('010').should == false
    '99999999999999999999'.upto('100000000000000000001').to_a.should ==
      %w[99999999999999999999 100000000000000000000 100000000000000000001]
  end

  it 'uses US-ASCII for decimal output and supports endless ranges' do
    ('008'.b..).first(3).should == %w[008 009 010]
    ('008'.b..).first(3).map(&:encoding).should == [Encoding::US_ASCII] * 3
    (:'009'..).first(2).should == %i[009 010]
    (''..).first(3).should == ['']
  end

  it 'computes successors before yielding mutable strings' do
    source = +'aa'
    values = []
    source.upto('ad') do |value|
      values << value.dup
      value.replace('az')
    end
    values.should == %w[aa ab ac ad]
    source.should == 'aa'
    'az'.upto('a{').take(3).should == %w[az ba bb]
  end

  it 'returns a block break and unwinds ensures across the iterator' do
    events = []
    result =
      ('008'..'11').each do |value|
        begin
          break :done if value == '009'
          events << value
        ensure
          events << :ensure
        end
      end
    result.should == :done
    events.should == ['008', :ensure, :ensure]
  end
end

describe 'String#undump' do
  it 'decodes Unicode codepoints separated by ASCII whitespace and returns UTF-8' do
    dumped = ('"\u{41' + "\t" + '1F600}"').b
    result = dumped.undump
    result.should == 'A😀'
    result.encoding.should == Encoding::UTF_8
    '"\u{}"'.b.undump.encoding.should == Encoding::UTF_8
  end

  it 'decodes escaped hashes and preserves unrecognized escapes' do
    '"\#\x41\q"'.undump.should == '#A\q'
  end

  it 'rejects malformed Unicode escapes and invalid codepoints' do
    -> { '"\u12XZ"'.undump }.should raise_error(RuntimeError, 'invalid Unicode escape')
    -> { '"\u{0000000}"'.undump }.should raise_error(RuntimeError, 'invalid Unicode escape')
    -> { '"\u{D800}"'.undump }.should raise_error(RuntimeError, 'invalid Unicode codepoint')
    -> { '"\u{110000}"'.undump }.should raise_error(RuntimeError, 'invalid Unicode codepoint (too large)')
  end

  it 'rejects encoding suffixes on Unicode escapes and null bytes anywhere in the dump' do
    -> { '"\u0041".force_encoding("UTF-8")'.undump }.should raise_error(
                 RuntimeError,
                 'dumped string contained Unicode escape but used force_encoding',
               )
    -> { ('"a".force_encoding("UTF-8")' + "\0").undump }.should raise_error(RuntimeError, 'string contains null byte')
  end
end

describe 'String quoting' do
  it 'uses the default inspect encoding and escapes incompatible characters' do
    external = Encoding.default_external
    internal = Encoding.default_internal
    input = 'é'.encode('ISO-8859-1')
    begin
      Encoding.default_external = Encoding::UTF_8
      Encoding.default_internal = nil
      input.inspect.should == '"\xE9"'
      input.inspect.encoding.should == Encoding::UTF_8

      Encoding.default_internal = input.encoding
      input.inspect.bytes.should == [34, 0xE9, 34]
      input.inspect.encoding.should == input.encoding
    ensure
      Encoding.default_internal = internal
      Encoding.default_external = external
    end
  end

  it 'escapes encoded interpolation markers and supplementary characters' do
    input = '#{word} 😀'.encode('UTF-16LE')
    input.inspect.should == '"\#{word} \u{1F600}"'
    dumped = input.dump
    dumped.encoding.should == Encoding::BINARY
    dumped.undump.should == input
  end

  it 'emits each byte of an invalid UTF-8 sequence' do
    input = "a\xF0\x9F".dup.force_encoding('UTF-8')
    input.inspect.should == '"a\xF0\x9F"'
    input.dump.should == '"a\xF0\x9F"'
  end
end

describe 'String comparisons' do
  it 'uses the sign of the reverse comparison when to_str returns nil' do
    other = Object.new
    def other.to_str
      nil
    end
    def other.<=>(_)
      -8.5
    end

    ('a' <=> other).should == 1
  end

  it 'terminates a recursive reverse comparison and can compare again' do
    other = Object.new
    def other.<=>(string)
      string <=> self
    end

    ('a' <=> other).should == nil
    def other.<=>(_)
      8
    end
    ('a' <=> other).should == -1
  end

  it 'compares ASCII case without changing multibyte trail bytes or rejecting invalid UTF-8' do
    input = 'Aア'.encode('Shift_JIS')
    input.casecmp('aア'.encode('Shift_JIS')).should == 0
    input.casecmp('aァ'.encode('Shift_JIS')).should == 1
    "A\xFF".force_encoding('UTF-8').casecmp("a\xFF".force_encoding('UTF-8')).should == 0
    'A'.encode('UTF-16LE').casecmp("A\xFF".force_encoding('UTF-16LE')).should == -1
  end

  it 'returns a boolean for folded empty strings and folds Unicode symbols' do
    ''.b.casecmp?(''.encode('UTF-16LE')).should == true
    :Straße.casecmp?(:STRASSE).should == true
    :é.casecmp?('é'.b.to_sym).should == nil
  end
end

describe 'String case conversion' do
  it 'maps supplementary Unicode letters and keeps uncased characters intact' do
    '𐐨😀ß'.upcase.should == '𐐀😀SS'
    '𐐀😀Σ'.downcase.should == '𐐨😀σ'
    'ǳABC'.capitalize.should == 'ǲabc'
  end

  it 'honors the case table of the receiver encoding' do
    'é'.encode('ISO-8859-1').upcase.bytes.should == [0xC9]
    'ß'.encode('ISO-8859-1').swapcase(:ascii).bytes.should == [0xDF]
    "\xE9".b.upcase.bytes.should == [0xE9]
    input = 'Aア'.encode('Shift_JIS')
    input.downcase(:ascii).bytes.should == [0x61, 0x83, 0x41]
  end

  it 'validates supplied options and distinguishes full conversion from ASCII conversion' do
    -> { 'a'.downcase(nil) }.should raise_error(ArgumentError, 'invalid option')
    -> { 'a'.downcase(:turkic, :ascii) }.should raise_error(ArgumentError, 'invalid second option')

    input = "A\xFF".dup.force_encoding('UTF-8')
    -> { input.downcase! }.should raise_error(ArgumentError, 'input string invalid')
    input.bytes.should == [0x41, 0xFF]
    input.downcase!(:ascii).should equal(input)
    input.bytes.should == [0x61, 0xFF]
    input.downcase!(:ascii).should == nil
  end
end

describe 'String line splitting' do
  it 'keeps reading the original bytes and encoding after the receiver changes' do
    input = +"first\nsecond\nlast"
    lines = []
    input.each_line do |line|
      lines << line
      input.replace('x'.encode('UTF-16LE'))
    end
    lines.should == ["first\n", "second\n", 'last']
    lines.map(&:encoding).should == [Encoding::UTF_8] * 3
  end

  it 'reads the current separator contents without following a shortened buffer' do
    separator = +','
    lines = []
    split = -> do
      'a,b,c'.each_line(separator) do |line|
        lines << line
        separator.replace(lines.size == 1 ? 'b,' : '')
      end
    end
    if updated_mri_strings
      split.should raise_error(RuntimeError, 'string modified')
      lines.should == ['a,']
    else
      split.call
      lines.should == %w[a, b ,c]
    end
  end

  it 'groups CRLF paragraph separators in an ASCII-incompatible encoding' do
    input = "a\r\n\r\n\r\nb".encode('UTF-16LE')
    input.lines('').map { |line| line.encode('UTF-8') }.should == ["a\r\n\r\n", 'b']
    input.lines('', chomp: true).map { |line| line.encode('UTF-8') }.should == %w[a b]
    "a\r\r\n\nb".lines('', chomp: true).should == ["a\r\r", 'b']
  end

  it 'yields the receiver itself when the separator is nil' do
    input = +"a\nb"
    input.lines(nil, chomp: true).first.should equal(input)
    ''.lines(nil).should == ['']
  end

  it 'honors a break and runs ensure in a line block' do
    events = []
    result =
      "a\nb".each_line(chomp: true) do |line|
        begin
          events << line
          break :stopped
        ensure
          events << :ensure
        end
      end
    result.should == :stopped
    events.should == ['a', :ensure]
  end
end

describe 'String character boundaries' do
  it 'reads and reverses complete UTF-16LE characters' do
    input = '😀z'.encode('UTF-16LE')
    input.chr.should == '😀'.encode('UTF-16LE')
    input.ord.should == 0x1F600
    input.reverse!.should equal(input)
    input.should == 'z😀'.encode('UTF-16LE')
  end

  it 'rechecks validity after reversing malformed UTF-8 bytes' do
    input = "\xA9\xC3".dup.force_encoding('UTF-8')
    input.chr.bytes.should == [0xA9]
    -> { input.ord }.should raise_error(ArgumentError, 'invalid byte sequence in UTF-8')
    input.valid_encoding?.should == false
    input.reverse!.should equal(input)
    input.valid_encoding?.should == true
    input.ord.should == 0xE9
  end
end

describe 'String transliteration' do
  it 'uses the last mapping for a repeated selector and recognizes escapes' do
    'ab'.tr('aba', 'xyz').should == 'zy'
    'a^-'.tr('\^\-', 'xy').should == 'axy'
    'a'.tr('a', 'bz-a').should == 'b'
  end

  it 'squeezes only adjacent translated characters and deletes with an empty replacement' do
    'abca'.tr_s('ac', 'x').should == 'xbx'
    'aabca'.tr_s('a-c', '').should == ''
    'aabca'.tr('^a', '').should == 'aaa'
  end

  it 'walks source and replacement ranges in their encoding' do
    input = 'ααβγ'.encode('UTF-16LE')
    from = 'α-γ'.encode('UTF-16LE')
    to = 'A-C'.encode('UTF-16LE')
    input.tr(from, to).should == 'AABC'.encode('UTF-16LE')
    input.tr_s!(from, to).should equal(input)
    input.should == 'ABC'.encode('UTF-16LE')
  end

  it 'adopts a compatible binary replacement encoding' do
    replacement = "\xFF".b
    input = +'ab'
    input.tr!('a', replacement).should equal(input)
    input.encoding.should == Encoding::BINARY
    input.bytes.should == [255, 98]

    input = +'ab'
    input.tr!('z', replacement).should == nil
    input.encoding.should == Encoding::UTF_8
    input.tr_s!('z', replacement).should equal(input)
    input.encoding.should == Encoding::BINARY
  end
end

describe 'String character selectors' do
  it 'keeps an empty intersection empty when later selectors are present' do
    'abbccc'.count('a', 'b', 'c').should == 0
    'abbccc'.delete('a', 'b', 'c').should == 'abbccc'
    'abbccc'.squeeze('a', 'b', 'c').should == 'abbccc'
    'abc'.count('', '^b').should == 0
  end

  it 'parses Unicode ranges and escaped selectors' do
    input = 'αββγδδ-^\\'
    input.count('α-γ').should == 4
    input.delete('α-γ').should == 'δδ-^\\'
    input.squeeze('α-γ').should == 'αβγδδ-^\\'
    input.count('\-\^\\\\').should == 3
  end

  it 'reads range syntax and boundaries in UTF-16LE' do
    input = 'αββγδ'.encode('UTF-16LE')
    selector = 'α-γ'.encode('UTF-16LE')
    input.count(selector).should == 4
    input.delete(selector).should == 'δ'.encode('UTF-16LE')
    input.squeeze(selector).should == 'αβγδ'.encode('UTF-16LE')
  end

  it 'reads the original contents for delete and the current contents for delete!' do
    %i[delete delete!].each do |method|
      input = +'aaab'
      selector = Object.new
      selector.define_singleton_method(:to_str) do
        input.replace('bbba')
        'b'
      end
      expected = method == :delete ? %w[aaa bbba] : %w[a a]
      [input.send(method, selector), input].should == expected
    end
  end

  it 'returns early from delete on an empty receiver' do
    ''.delete.should == ''
    ''.freeze.delete!(:unused).should == nil
  end
end

describe 'String search predicates' do
  it 'matches a regexp at the start using the original regexp and capture offsets' do
    pattern = /a\K(?<letter>b)/
    'ab'.start_with?(pattern).should == true
    Regexp.last_match.regexp.should equal(pattern)
    Regexp.last_match[:letter].should == 'b'
    Regexp.last_match.begin(0).should == 1

    'xab'.start_with?(pattern, 'x').should == true
    Regexp.last_match.should == nil
  end

  it 'finds literal needles only at character boundaries' do
    input = 'AA'.encode('UTF-16LE')
    unaligned = "\x00\x41".force_encoding('UTF-16LE')

    input.include?(unaligned).should == false
    input.include?('A'.encode('UTF-16LE')).should == true
  end
end

describe 'String interpolation runtime behavior' do
  it 'uses a String fragment directly even if it overrides to_s' do
    fragment = +'fragment'
    def fragment.to_s
      raise 'unexpected conversion'
    end

    "a#{fragment}b".should == 'afragmentb'
  end

  it 'adopts a binary fragment encoding and passes it to an interpolated regexp' do
    fragment = "\xFF".b
    "a#{fragment}b".encoding.should == Encoding::BINARY
    regexp = /#{fragment}/
    regexp.encoding.should == Encoding::BINARY
    regexp.match?(fragment).should == true
  end

  it 'propagates a throw from to_s and retries once-only interpolation' do
    fragment = Object.new
    calls = 0
    events = []
    fragment.define_singleton_method(:to_s) do
      calls += 1
      throw :stop, :interrupted if calls == 1
      'a'
    end
    interpolate = -> do
      begin
        /#{fragment}/o
      ensure
        events << :ensure
      end
    end

    catch(:stop) { interpolate.call }.should == :interrupted
    interpolate.call.match?('a').should == true
    interpolate.call.match?('a').should == true
    calls.should == 2
    events.should == %i[ensure ensure ensure]
  end
end

describe 'String replacement expansion' do
  it 'preserves null bytes before and after a reference' do
    'abc'.sub(/b/, "x\0z").should == "ax\0zc"
    'abba'.gsub(/b/, "x\0<\\&>\0z").should == "ax\0<b>\0zx\0<b>\0za"
  end

  it 'reads replacement syntax in the replacement encoding' do
    input = 'abbc'.encode('UTF-16LE')
    pattern = Regexp.new('b'.encode('UTF-16LE'))
    replacement = '<\&>'.encode('UTF-16LE')

    input.sub(pattern, replacement).should == 'a<b>bc'.encode('UTF-16LE')
    input.gsub(pattern, replacement).should == 'a<b><b>c'.encode('UTF-16LE')
  end

  it 'validates named references and expands unmatched groups to empty strings' do
    pattern = /(?<first>a)?(?<second>b)/
    'bc'.sub(pattern, '<\k<first>\k<second>>').should == '<b>c'
    'bc'.sub(pattern, '<\1\+>').should == '<b>c'
    -> { 'bc'.sub(pattern, '\k<missing>') }.should raise_error(IndexError, 'undefined group name reference: missing')
    -> { 'bc'.sub(pattern, '\k<first') }.should raise_error(RuntimeError, 'invalid group name reference format')
  end
end

describe 'String substitution' do
  it 'coerces the replacement before the pattern and only once' do
    calls = []
    replacement = Object.new
    replacement.define_singleton_method(:to_hash) do
      calls << :replacement
      { 'b' => 'B' }
    end
    pattern = Object.new
    pattern.define_singleton_method(:to_str) do
      calls << :pattern
      'b'
    end

    'abba'.gsub(pattern, replacement).should == 'aBBa'
    calls.should == %i[replacement pattern]
  end

  it 'returns the receiver when a bang substitution matches identical bytes' do
    %i[sub! gsub!].each do |method|
      input = +'aba'
      input.send(method, /a/, 'a').should equal(input)
      input.send(method, /z/, 'z').should == nil
    end
  end

  it 'runs ensure and leaves the receiver intact when a bang substitution block breaks' do
    input = +'aba'
    seen = []
    result =
      input.gsub!(/a/) do |part|
        begin
          seen << part
          break :stopped
        ensure
          seen << :ensure
        end
      end
    result.should == :stopped
    seen.should == ['a', :ensure]
    input.should == 'aba'
  end

  it 'keeps earlier matches intact and searches the edited receiver after a same-size change' do
    input = +'aaaa'
    subjects = []
    result =
      input.gsub(/a/) do
        subjects << $~.string
        input.setbyte(3, 98) if subjects.size == 2
        'x'
      end
    result.should == 'xxxb'
    subjects.should == %w[aaaa aaaa aaab]
  end

  it 'rejects a resized receiver from a replacement callback before reusing match offsets' do
    input = +'aba'
    replacement =
      Hash.new do
        input.clear
        'x'
      end
    -> { input.gsub(/a/, replacement) }.should raise_error(RuntimeError, 'string modified')
  end
end

describe 'String regexp matching' do
  it 'compiles string patterns in their original encoding' do
    input = 'aab'.encode('UTF-16LE')
    pattern = '.b'.encode('UTF-16LE')
    input.match(pattern)[0].should == 'ab'.encode('UTF-16LE')
    input.match?(pattern, 1).should == true
    input.match?(pattern, 2).should == false
  end

  it 'converts patterns through to_str without updating the last match for match?' do
    pattern = Object.new
    def pattern.to_str
      '.b'
    end

    /previous/.match('previous')
    'aab'.match?(pattern).should == true
    Regexp.last_match[0].should == 'previous'
    'aab'.match(pattern)[0].should == 'ab'
  end

  it 'uses the builtin regexp predicate even when the pattern overrides match?' do
    pattern = /b/.dup
    def pattern.match?(*)
      raise 'unexpected call'
    end

    'ab'.match?(pattern).should == true
  end

  it 'rejects a pattern that only responds to =~' do
    pattern = Object.new
    def pattern.=~(_)
      raise 'unexpected call'
    end

    -> { 'a'.match(pattern) }.should raise_error(TypeError, 'wrong argument type Object (expected Regexp)')
    -> { 'a'.match?(pattern) }.should raise_error(TypeError, 'wrong argument type Object (expected Regexp)')
  end
end

describe 'String#split runtime behavior' do
  it 'raises if a yielding split changes the receiver size' do
    [',', /,/, ' ', ''].each do |separator|
      input = +'a,b,c'
      -> { input.split(separator) { input.clear } }.should raise_error(RuntimeError, 'string modified')
    end
  end

  it 'accepts same-size edits without holding the old bytes through the block' do
    input = +'a,b,c'
    parts = []
    input.split(',') do |part|
      parts << part
      input.setbyte(2, 'x'.ord)
    end
    parts.should == %w[a x c]
  end

  it 'searches for regexp separators in the edited receiver after yielding' do
    input = +'a,b,c,d'
    parts = []
    input.split(/,/) do |part|
      parts << part
      input.setbyte(3, '!'.ord) if parts.size == 1
    end
    parts.should == %w[a b!c d]
  end

  it 'checks regexp initialization even on an empty receiver' do
    -> { ''.split(Regexp.allocate) }.should raise_error(TypeError, 'uninitialized Regexp')
  end

  it 'raises if a yielding split changes the literal separator size' do
    separator = +','
    -> { 'a,b,c'.split(separator) { separator.clear } }.should raise_error(RuntimeError, 'string modified')
  end
end

describe 'string' do
  it 'processes backslashes properly' do
    "foo\\bar".should == 'foo' + "\\" + 'bar'
  end

  describe '#inspect' do
    it 'returns a code representation of the string' do
      'foo'.inspect.should == '"foo"'
      "foo\nbar".inspect.should == "\"foo\\nbar\""
      'foo#bar'.inspect.should == '"foo#bar"'
      'foo#{1+1}'.inspect.should == '"foo\\#{1+1}"'
      "foo\x1f".encode('utf-8').inspect.should == '"foo\\u001F"'
      "foo\x00\x04".encode('utf-8').inspect.should == '"foo\\u0000\\u0004"'
      "foo\x00\x04".encode('ascii-8bit').inspect.should == '"foo\\x00\\x04"'
      '😉🤷'.inspect.should == "\"😉🤷\"" unless RUBY_PLATFORM =~ /openbsd/
    end

    it 'represents character escapes' do
      enc = Encoding::ASCII_8BIT
      0.chr(enc).inspect.should == '"\x00"'
      1.chr(enc).inspect.should == '"\x01"'
      2.chr(enc).inspect.should == '"\x02"'
      3.chr(enc).inspect.should == '"\x03"'
      4.chr(enc).inspect.should == '"\x04"'
      5.chr(enc).inspect.should == '"\x05"'
      6.chr(enc).inspect.should == '"\x06"'
      7.chr(enc).inspect.should == '"\a"'
      8.chr(enc).inspect.should == '"\b"'
      9.chr(enc).inspect.should == '"\t"'
      10.chr(enc).inspect.should == '"\n"'
      11.chr(enc).inspect.should == '"\v"'
      12.chr(enc).inspect.should == '"\f"'
      13.chr(enc).inspect.should == '"\r"'
      14.chr(enc).inspect.should == '"\x0E"'
      15.chr(enc).inspect.should == '"\x0F"'
      16.chr(enc).inspect.should == '"\x10"'
      17.chr(enc).inspect.should == '"\x11"'
      18.chr(enc).inspect.should == '"\x12"'
      19.chr(enc).inspect.should == '"\x13"'
      20.chr(enc).inspect.should == '"\x14"'
      21.chr(enc).inspect.should == '"\x15"'
      22.chr(enc).inspect.should == '"\x16"'
      23.chr(enc).inspect.should == '"\x17"'
      24.chr(enc).inspect.should == '"\x18"'
      25.chr(enc).inspect.should == '"\x19"'
      26.chr(enc).inspect.should == '"\x1A"'
      27.chr(enc).inspect.should == '"\e"'
      28.chr(enc).inspect.should == '"\x1C"'
      29.chr(enc).inspect.should == '"\x1D"'
      30.chr(enc).inspect.should == '"\x1E"'
      31.chr(enc).inspect.should == '"\x1F"'
      127.chr(enc).inspect.should == '"\x7F"'
      128.chr(enc).inspect.should == '"\x80"'
    end
  end

  describe '#size' do
    it 'returns the number of characters in the string' do
      '😉😉😉'.encode('utf-8').size.should == 3
      'foo bar'.size.should == 7
    end
  end

  describe '#length' do
    it 'returns the number of characters in the string' do
      '😉😉😉'.encode('utf-8').length.should == 3
      'foo bar'.length.should == 7
    end
  end

  describe '#<=>' do
    it 'should return -1 if lhs is less than rhs' do
      ('a' <=> 'b').should == -1
      ('a' <=> 'z').should == -1
    end

    it 'should return 1 if lhs is greater than rhs' do
      ('b' <=> 'a').should == 1
      ('z' <=> 'a').should == 1
    end

    it 'should return 0 if both sides are equal' do
      ('a' <=> 'a').should == 0
      ('z' <=> 'z').should == 0
    end
  end

  describe '#<' do
    it 'returns true if lhs is alphabetically less than rhs' do
      ('a' < 'b').should == true
      ('a' < 'a').should == false
      ('z' < 'aa').should == false
    end
  end

  describe '#<=' do
    it 'returns true if lhs is alphabetically less than rhs' do
      ('a' <= 'b').should == true
      ('a' <= 'a').should == true
      ('z' <= 'aa').should == false
    end
  end

  describe '#[]=' do
    it 'works well with [start, end] calls where start > 0' do
      string = +'123456789012'
      string[10, 5] = 'abcde'
      string.should == '1234567890abcde'
    end
  end

  describe '#bytes' do
    it 'returns an array of byte values' do
      'foo'.bytes.should == [102, 111, 111]
    end
  end

  describe '#ord' do
    it 'returns the character code for the first character of the string' do
      ' '.ord.should == 32
      'a'.ord.should == 97
      'abc'.ord.should == 97
      'ă'.encode('utf-8').ord.should == 259
      '”'.encode('utf-8').ord.should == 8221
      '😉'.encode('utf-8').ord.should == 128_521
      '😉😉😉'.encode('utf-8').ord.should == 128_521
    end

    it 'raises an error if the string is empty' do
      -> { ''.ord }.should raise_error(ArgumentError, 'empty string')
    end
  end

  describe '#encode' do
    it 'changes the encoding while reinterpreting the characters' do
      s = 'abc123'.encode 'utf-8'
      s.encoding.should == Encoding::UTF_8

      # change to binary
      s2 = s.encode 'ascii-8bit'
      s2.encoding.should == Encoding::ASCII_8BIT
      s2.should == 'abc123'

      # change back to utf-8
      s3 = s2.encode 'utf-8'
      s3.encoding.should == Encoding::UTF_8
      s3.should == 'abc123'

      # change from binary to binary (no change)
      s4 = "\x86\x86\x86".b.encode 'ascii-8bit'
      s4.should == "\x86\x86\x86".b
    end

    it 'raises an error if a character cannot be converted to the new encoding' do
      s = 'abc 😢'.encode 'utf-8'
      s.encoding.should == Encoding::UTF_8
      -> { s.encode 'ascii-8bit' }.should raise_error(
                   Encoding::UndefinedConversionError,
                   'U+1F622 from UTF-8 to ASCII-8BIT',
                 )
      s = 'xyz 🥺'.encode 'utf-8'
      s.encoding.should == Encoding::UTF_8
      -> { s.encode 'ascii-8bit' }.should raise_error(
                   Encoding::UndefinedConversionError,
                   'U+1F97A from UTF-8 to ASCII-8BIT',
                 )
    end

    it 'raises an error if the encoding converter does not exist' do
      s = 'abc 😢'.encode 'utf-8'
      -> { s.encode 'bogus-fake-encoding' }.should raise_error(StandardError) # TODO: not actually the right error ;-)
    end

    it 'does not raise an error when encoding binary to binary' do
      "\xFF".dup.force_encoding('ASCII-8BIT').encode('ASCII-8BIT').should == "\xFF".dup.force_encoding('ASCII-8BIT')
    end

    context 'UTF-16BE' do
      it 'encodes and decodes two-byte characters' do
        s = 'é'.encode(Encoding::UTF_16BE, Encoding::UTF_8)
        s.bytes.should == [0, 233]
        s.encode(Encoding::UTF_8, Encoding::UTF_16BE).bytes.should == [195, 169]
      end

      it 'encodes and decodes four-byte characters' do
        s = '😢'.encode(Encoding::UTF_16BE, Encoding::UTF_8)
        s.bytes.should == [216, 61, 222, 34]
        s.encode(Encoding::UTF_8, Encoding::UTF_16BE).bytes.should == [240, 159, 152, 162]
      end
    end
  end

  describe 'regexp dispatch and string conversion' do
    it 'yields the result of an overridden Regexp#match' do
      regexp_class =
        Class.new(Regexp) do
          def match(subject, &block)
            [subject, block]
          end
        end
      'abc'.match(regexp_class.new('b')) { |result| result }.should == ['abc', nil]
    end

    it 'publishes the match before a block exits' do
      result = catch(:matched) { 'abc'.match(/(b)/) { |match| throw :matched, [$1, match[0]] } }
      result.should == %w[b b]
      $1.should == 'b'
    end

    it 'sends the reverse match even to a private method' do
      matcher =
        Class
          .new do
            private

            def =~(string)
              string
            end
          end
          .new
      string = String.new('abc')
      (string =~ matcher).should.equal?(string)
      (string =~ nil).should be_nil
    end

    it 'respects a custom respond_to? when attempting to_str' do
      object = Object.new
      def object.to_str
        raise 'unexpected conversion'
      end
      def object.respond_to?(*)
        false
      end
      String.try_convert(object).should be_nil
    end
  end

  describe '#force_encoding' do
    it 'recomputes cached validity when the encoding changes' do
      string = "\xFF".dup
      string.should_not.valid_encoding?
      string.force_encoding(Encoding::BINARY).should.equal?(string)
      string.should.valid_encoding?
      string.force_encoding(Encoding::UTF_8)
      string.should_not.valid_encoding?
      string.bytes.should == [255]
    end

    it 'changes the encoding without reinterpreting the characters' do
      s = ''.encode 'utf-8'
      s.encoding.should == Encoding::UTF_8
      s.force_encoding 'ascii-8bit'
      s.encoding.should == Encoding::ASCII_8BIT
    end
  end

  describe '#each_byte' do
    it 'resumes at the same offset after a collecting block replaces the string' do
      string = 'ab'.b
      seen = []
      result =
        string.each_byte do |byte|
          GC.start
          seen << byte
          string.replace("a\x00\xFE".b) if seen.size == 1
          break :done if seen.size == 3
        end
      result.should == :done
      seen.should == [97, 0, 254]
    end
  end

  describe 'whitespace stripping' do
    it 'trims complete UTF-16 and UTF-32 code units on either side' do
      [Encoding::UTF_16LE, Encoding::UTF_16BE, Encoding::UTF_32LE, Encoding::UTF_32BE].each do |encoding|
        string = "\0 \t🙂x\r \0".encode(encoding)
        string.lstrip.should == "🙂x\r \0".encode(encoding)
        string.rstrip.should == "\0 \t🙂x".encode(encoding)
        string.strip.should == '🙂x'.encode(encoding)

        left = string.dup
        left.lstrip!.should equal(left)
        left.should == "🙂x\r \0".encode(encoding)
        right = string.dup
        right.rstrip!.should equal(right)
        right.should == "\0 \t🙂x".encode(encoding)
        string.strip!.should equal(string)
        string.should == '🙂x'.encode(encoding)
        string.strip!.should be_nil
      end
    end
  end

  describe '#each_char' do
    it 'yields to the block each character' do
      result = []
      'foo'.each_char { |char| result << char }
      result.should == %w[f o o]
    end
  end

  describe '#chars' do
    it 'returns an array of characters' do
      'foo'.chars.should == %w[f o o]
      s = '😉”ăa'.encode 'utf-8'
      s.chars.should == %w[😉 ” ă a]
      s.force_encoding 'ascii-8bit'
      s.chars.map { |c| c.ord }.should == [240, 159, 152, 137, 226, 128, 157, 196, 131, 97]
    end

    it 'returns characters from an improperly-encoded string' do
      "\xF0\x9F\x98\x81".chars.should == ['😁'] # proper four bytes
      "\xF0\x9F\x98".chars.should == ["\xF0", "\x9F", "\x98"]
      "\xF0\x9F".chars.should == ["\xF0", "\x9F"]
      "\xF0".chars.should == ["\xF0"]

      # second byte doesn't match 10xxxxxx
      "\xF0x\x9F\x81".chars.should == ["\xF0", 'x', "\x9F", "\x81"]

      # third byte doesn't match 10xxxxxx
      "\xF0\x9Fx\x81".chars.should == ["\xF0", "\x9F", 'x', "\x81"]

      # fourth byte doesn't match 10xxxxxx
      "\xF0\x9F\x98x".chars.should == ["\xF0", "\x9F", "\x98", 'x']
    end
  end

  describe 'initialization and replacement' do
    it 'leaves the receiver intact when initialization options are invalid' do
      string = String.new('original')
      -> { string.send(:initialize, 'replacement', encoding: 'not-an-encoding') }.should raise_error(ArgumentError)
      -> { string.send(:initialize, 'replacement', capacity: false) }.should raise_error(TypeError)
      string.should == 'original'
    end

    it 'clears existing content when only a non-nil capacity is supplied' do
      string = String.new('é')
      encoding = string.encoding
      string.send(:initialize, capacity: nil).should.equal?(string)
      string.should == 'é'
      string.send(:initialize, capacity: -1).should.equal?(string)
      string.should == ''
      string.encoding.should == encoding
    end

    it 'rechecks frozen state after converting the replacement' do
      string = String.new('original')
      replacement = Object.new
      replacement.define_singleton_method(:to_str) do
        string.freeze
        'replacement'
      end
      -> { string.replace(replacement) }.should raise_error(FrozenError)
      string.should == 'original'
    end

    it 'clears a string with cached invalid encoding without changing its encoding' do
      string = "\xFF".dup
      string.should_not.valid_encoding?
      string.clear.should.equal?(string)
      string.encoding.should == Encoding::UTF_8
      string.should.valid_encoding?
    end
  end

  describe '#slice!' do
    it 'removes the entire multibyte character' do
      string = String.new('éあb')
      string.slice!(1).should == 'あ'
      string.should == 'éb'
      string.should.valid_encoding?
    end

    it 'leaves the receiver intact for empty spans' do
      string = String.new('abc')
      string.slice!(3, 1).should == ''
      string.slice!(2..0).should == ''
      string.should == 'abc'
    end

    it 'copies the literal result before editing an aliased receiver' do
      string = String.new('abc')
      string.slice!(string).should == 'abc'
      string.should == ''
    end

    it 'removes a named capture and retains the original match' do
      string = String.new('abc')
      string.slice!(/a(?<part>b)/, :part).should == 'b'
      string.should == 'ac'
      $~[0].should == 'ab'
    end

    it 'resolves numeric bounds against the receiver after coercion' do
      string = String.new('abcdef')
      count = Object.new
      count.define_singleton_method(:to_int) do
        string.replace('x')
        2
      end
      string.slice!(1, count).should == ''
      string.should == 'x'
    end
  end

  describe '#[]' do
    it 'clips an enormous slice length to the remaining characters' do
      'aあb'[1, (1 << 63) - 1].should == 'あb'
    end

    it 'normalizes the range before coercion can resize the string' do
      string = String.new('abcdef')
      start = Object.new
      start.define_singleton_method(:<=>) { |_| 0 }
      start.define_singleton_method(:to_int) do
        string.replace('こんにちは')
        -3
      end
      string[start..-1].should == 'ちは'
    end

    it 'coerces a regexp capture index once and only after a match' do
      calls = 0
      index = Object.new
      index.define_singleton_method(:to_int) do
        calls += 1
        1
      end
      'abc'[/a(?<part>b)/, index].should == 'b'
      'abc'[/z(b)/, index].should be_nil
      calls.should == 1
      'abc'[/a(?<part>b)/, :part].should == 'b'
      $~[0].should == 'ab'
    end

    it 'finds a string slice only at compatible character boundaries' do
      continuation = "\xA9".force_encoding(Encoding::UTF_8)
      'é'[continuation].should be_nil
      -> { 'é'[continuation.b] }.should raise_error(Encoding::CompatibilityError)
    end

    it 'returns the character at the given index' do
      s = '😉”ăa'.encode 'utf-8'
      s[0].should == '😉'
      s[1].should == '”'
      s[2].should == 'ă'
      s[3].should == 'a'
    end

    it 'returns nil if the index is past the end' do
      s = '😉”ăa'.encode 'utf-8'
      s[4].should == nil
    end

    it 'returns the character from the end given a negative index' do
      s = '😉”ăa'.encode 'utf-8'
      s[-1].should == 'a'
      s[-2].should == 'ă'
      s[-3].should == '”'
      s[-4].should == '😉'
    end

    it 'returns nil if the negative index is too small' do
      s = '😉”ăa'.encode 'utf-8'
      s[-5].should == nil
    end

    context 'given a range' do
      it 'returns a substring' do
        s = '😉”ăa'.encode 'utf-8'
        s[1..-1].should == '”ăa'
        s = 'hello'
        s[1..-1].should == 'ello'
        s = 'n'
        s[1..-1].should == ''
      end

      it 'returns proper result for a range out of bounds' do
        'hello'[-2..0].should == ''
        'hello'[2..100].should == 'llo'
        ''[1..2].should == nil
        'a'[1..2].should == ''
        'ab'[1..2].should == 'b'
      end

      it 'returns proper result for a range with negative or nil begin' do
        'hello'[..2].should == 'hel'
        '😉”ăa'[..2].should == '😉”ă'
        'hello'[-2..-1].should == 'lo'
        'hello'[-100..100].should == nil
      end

      it 'returns proper result for a range with negative or nil end' do
        'hello'[2..-1].should == 'llo'
        'hello'[2..-100].should == ''
        'hello'[2..].should == 'llo'
        '😉”ăa'[2..].should == 'ăa'
        'hello'[100..].should == nil
      end

      it 'returns nil for a range that starts beyond the end of the string' do
        s = 'hello'
        s[90..100].should == nil
      end
    end

    context 'given a beginless range' do
      it 'returns a substring from the start of the string' do
        s = 'hello'
        s[..2].should == 'hel'
      end
    end

    context 'given an endless range' do
      it 'returns a substring to the end of the string' do
        s = 'hello'
        s[2..].should == 'llo'
        s[2...].should == 'llo'
      end
    end

    context 'given a range on a binary string' do
      it 'returns a substring' do
        s = 'abcdefg'.b
        s.encoding.should == Encoding::ASCII_8BIT
        s[1..-1].should == 'bcdefg'
        s[1...-1].should == 'bcdef'
        s = 'hello'
        s[1..-1].should == 'ello'
        s = 'n'
        s[1..-1].should == ''
        s[2..-1].should == nil
      end
    end

    context 'given a string' do
      it 'should return a copy of the index if it matches' do
        idx = 'lo'
        hello = 'hello'
        match = hello[idx]
        match << 'x'
        idx.should == 'lo'

        idx = 'lo'
        cls = Class.new(String)
        hello = cls.new('hello')
        match = hello[idx]
        match << 'x'
        idx.should == 'lo'
      end
    end
  end

  describe '#[]=' do
    it 'returns passed string' do
      str = +'abc'
      (str[1] = 'x').should == 'x'
    end

    it 'normalizes a range at either end and inserts into a reversed range' do
      string = String.new('abcd')
      string[4..].should == ''
      string[4..] = 'e'
      string[..-5] = 'A'
      string[4...2] = 'x'
      string.should == 'Abcdxe'
    end

    it 'writes a named regexp capture and retains the full match' do
      string = String.new('abc')
      string[/a(?<part>b)/, :part] = 'é'
      string.should == 'aéc'
      $~[0].should == 'ab'
    end

    it 'returns the original replacement and uses the live string after coercion' do
      string = String.new('abcd')
      replacement = Object.new
      replacement.define_singleton_method(:to_str) do
        string.replace('12345')
        'x'
      end
      string.send(:[]=, -1, replacement).should.equal?(replacement)
      string.should == '1234x'
    end

    it 'handles overlapping replacement bytes and an oversized character count' do
      string = String.new('あbc')
      string[1, (1 << 63) - 1] = string
      string.should == 'ああbc'
      -> { string.send(:[]=, 0) }.should raise_error(ArgumentError)
    end
  end

  describe '#succ' do
    context 'given a single character' do
      it 'returns the next character' do
        'a'.succ.should == 'b'
        'm'.succ.should == 'n'
        'A'.succ.should == 'B'
        'M'.succ.should == 'N'
        '0'.succ.should == '1'
      end

      it 'loops on z' do
        'z'.succ.should == 'aa'
      end

      it 'loops on Z' do
        'Z'.succ.should == 'AA'
      end

      it 'loops on 9' do
        '9'.succ.should == '10'
      end
    end

    context 'given multiple characters' do
      it 'loops on z' do
        'az'.succ.should == 'ba'
        'aaz'.succ.should == 'aba'
        'zzz'.succ.should == 'aaaa'
      end
    end # TODO: handle mixed case, e.g. 'Az' and 'Zz'

    context 'given a character outside alphanumeric range' do
      it 'returns the next character' do
        '👍'.succ.should == '👎'
      end
    end
  end

  describe '#index' do
    it 'returns the character index of the substring' do
      s = 'tim is 😉 ok'.encode 'utf-8'
      s.index('tim').should == 0
      s.index('is').should == 4
      s.index('😉').should == 7
      s.index('ok').should == 9
    end

    it 'returns nil if the substring cannot be found' do
      s = 'tim is ok'
      s.index('rocks').should == nil
    end
  end

  describe '#start_with?' do
    it 'returns true if the string starts with the given substring' do
      s = 'tim morgan'
      s.start_with?('tim').should be_true
      s.start_with?('t').should be_true
      s.start_with?('').should be_true
      s.start_with?('x').should be_false
      s.start_with?('xxxxxxxxxxxxxxx').should be_false
    end
  end

  describe '#end_with?' do
    it 'returns true if the string ends with the given substring' do
      s = 'tim morgan'
      s.end_with?('tim morgan').should be_true
      s.end_with?('morgan').should be_true
      s.end_with?('n').should be_true
      s.end_with?('').should be_true
      s.end_with?('x').should be_false
      s.end_with?('xxxxxxxxxxxxxxx').should be_false
    end
  end

  describe '#empty?' do
    it 'returns true if the string has a length of 0' do
      ''.empty?.should be_true
      'x'.empty?.should be_false
    end
  end

  describe '#sub' do
    it 'returns a duped string if no substitution was made' do
      s = 'tim is ok'
      s.sub('is cool', '').object_id.should != s.object_id
      s.sub(/is cool/, '').object_id.should != s.object_id
    end

    it 'replaces the matching string' do
      s = 'tim is ok'
      s.sub('is ok', 'rocks').should == 'tim rocks'
      s.should == 'tim is ok'
      s.sub(' is ok', '').should == 'tim'
      s.sub('bogus', '').should == 'tim is ok'
    end

    it 'replaces the matching regex' do
      s = 'tim is ok'
      s.sub(/is ok/, 'rocks').should == 'tim rocks'
      s.should == 'tim is ok'
      s.sub(%r{ is ok}, '').should == 'tim'
      s.sub(/is.*/, 'rocks').should == 'tim rocks'
      s.sub(/bogus/, '').should == 'tim is ok'
    end

    it 'substitutes back references' do
      '0b1101011'.sub(/0b([01]+)/, 'the binary number is \1').should == 'the binary number is 1101011'
      'abc'.sub(/([a-z]+)/, '\0def').should == 'abcdef'
    end

    it 'raises an error if the arguments are of the wrong type' do
      -> { 'foo'.sub(1, 'bar') }.should raise_error(TypeError, 'wrong argument type Integer (expected Regexp)')
      -> { 'foo'.sub(:foo, 'bar') }.should raise_error(TypeError, 'wrong argument type Symbol (expected Regexp)')
      -> { 'foo'.sub('foo', :bar) }.should raise_error(TypeError, 'no implicit conversion of Symbol into String')
    end

    it 'replaces with the result of calling the block if a block is given' do
      'ruby is fun'.sub('ruby') { 'RUBY' }.should == 'RUBY is fun'
      'ruby is fun'.sub(/ruby/) { 'RUBY' }.should == 'RUBY is fun'
      'ruby is fun'.sub(/ruby/) { |m| m.to_s.upcase }.should == 'RUBY is fun'
    end
  end

  describe '#gsub' do
    it 'keeps binary encoding when replacing percent escapes with ASCII and binary bytes' do
      replacements = { '%7B' => 123.chr, '%FF' => 255.chr, '%7D' => 125.chr, '+' => ' ' }
      input = '%7Bkey+%FF%7D'.b * 1000
      result = input.gsub(/\+|%\h\h/, replacements)
      result.encoding.should == Encoding::BINARY
      result.should == "{key \xFF}".b * 1000
    end

    it 'returns a copy of the string with all matching substrings replaced' do
      s = 'foo bar foo bar'
      s.gsub(/foo/, 'bar').should == 'bar bar bar bar'
      s.gsub(/foo/, 'foo foo').should == 'foo foo bar foo foo bar'
      s.gsub(/bar/, 'foo').should == 'foo foo foo foo'
      s.gsub(/bar/) { |m| m.upcase }.should == 'foo BAR foo BAR'
      'abc'.gsub(/([a-z])/, '\0-').should == 'a-b-c-'
    end
  end

  describe 'integer text and checksums' do
    it 'uses the octal base for an underscored leading zero' do
      '0_77'.to_i(0).should == 63
      '0_99'.to_i(0).should == 0
      Integer('0_99', exception: false).should be_nil
    end

    it 'uses the same digits in strict and prefix parsing for large integers' do
      digits = '-0x8000_0000_0000_0000_0000'
      expected = -(2**79)
      digits.hex.should == expected
      digits.oct.should == expected
      "#{digits} trailing".to_i(0).should == expected
      Integer(" \v#{digits} ").should == expected
      Integer("#{digits} trailing", exception: false).should be_nil
      Integer(' ', exception: false).should be_nil
      Integer("12\0junk", exception: false).should be_nil
    end

    it 'sums unsigned bytes and applies the requested bit width' do
      string = "\xFF".b * 300
      string.sum(0).should == 76_500
      string.sum.should == 10_964
      string.sum(8).should == 212
      -> { string.sum(2**32) }.should raise_error(RangeError)
      -> { '12'.to_i(2**32 + 10) }.should raise_error(RangeError)
    end
  end

  describe '#to_i' do
    it 'returns an Integer by recognizing digits in the string' do
      '12345'.to_i.should == 12_345
      ' 12345'.to_i.should == 12_345
      ' 123 45'.to_i.should == 123
      '99 red balloons'.to_i.should == 99
      '0a'.to_i.should == 0
      '0a'.to_i(16).should == 10
      '0A'.to_i(16).should == 10
      'hello'.to_i.should == 0
      '1100101'.to_i(2).should == 101
      '1100101'.to_i(8).should == 294_977
      '1100101'.to_i(10).should == 1_100_101
      '1100101'.to_i(16).should == 17_826_049
    end
  end

  describe '#to_f' do
    it 'returns a Float by recognizing digits in the string' do
      '1.1'.to_f.should be_close(1.1, TOLERANCE)
      '1'.to_f.should be_close(1.0, TOLERANCE)
      '1.0'.to_f.should be_close(1.0, TOLERANCE)
      '9.9a'.to_f.should be_close(9.9, TOLERANCE)
      'a'.to_f.should be_close(0.0, TOLERANCE)
      ''.to_f.should be_close(0.0, TOLERANCE)
    end

    it 'reads floating-point prefixes and preserves signed zero' do
      '0x1.8p2'.to_f.should == 0.0
      ' -0x1.8p2 trailing'.to_f.should == -6.0
      '-0x1p_2'.to_f.should == 0.0
      '1.e+'.to_f.should == 1.0
      (1.0 / '-1e-999'.to_f).should == -Float::INFINITY
    end

    it 'validates the entire String for Kernel.Float' do
      Float(' 0x1.8p2 ').should == 6.0
      Float('1.e-2').should be_close(0.01, TOLERANCE)
      ['1.e+', '1__2', '0x_1', "1\0"].each { |text| Float(text, exception: false).should == nil }
      -> { Float('1'.encode('UTF-16LE'), exception: false) }.should raise_error(Encoding::CompatibilityError)
    end

    it 'removes separators from long floating-point text' do
      text = '1.5' + '_0' * 100 + 'e1'
      Float(text).should == 15.0
      "#{text} trailing".to_f.should == 15.0
    end
  end

  describe '#to_r' do
    it 'reduces a zero coefficient without building a decimal power' do
      '0e9000000'.to_r.should eql(Rational(0))
      Rational('0e-9000000/3').should eql(Rational(0))
      Complex('0e9000000/1i').imaginary.should eql(0)
      Rational('0e9000000/0', exception: false).should be_nil
      -> { '0e9000000/0'.to_r }.should raise_error(ZeroDivisionError, 'divided by 0')
    end

    it 'converts decimal coefficients and exponents exactly' do
      '1_234.5_6e-2/0.2'.to_r.should == Rational(15_432, 250)
      '-123456789012345678901234567890.12'.to_r.should == Rational(-12_345_678_901_234_567_890_123_456_789_012, 100)
      '2.5e-30'.to_r.should == Rational(1, 4 * 10**29)
    end

    it 'uses a valid numeric prefix and handles a zero denominator' do
      '  .5/2.5 tail'.to_r.should == Rational(1, 5)
      '1_/2'.to_r.should == Rational(1)
      -> { '1/0'.to_r }.should raise_error(ZeroDivisionError)
    end

    it 'shares exact decimal parsing with Kernel.Rational' do
      Rational('1.2', '0.03').should == Rational(40)
      Rational(1, '0.3').should == Rational(10, 3)
      Rational('0.3', Rational(1, 7)).should == Rational(21, 10)
      Rational('1/0', exception: false).should == nil
      Rational("1\0", exception: false).should == nil
      -> { Rational('1.2xyz') }.should raise_error(ArgumentError)
    end
  end

  describe '#to_c' do
    it 'ignores whitespace' do
      "\t1".to_c.should == 1
      "\n1".to_c.should == 1
      "\v1".to_c.should == 1
      "\f1".to_c.should == 1
      "\r1".to_c.should == 1
    end

    it 'stops on non-printable ascii chars' do
      (Array(0x00..0x08) + Array(0x0E..0x1F) + [0x7F]).each { |c| "#{c.chr(Encoding::ASCII_8BIT)}1".to_c.should == 0 }
    end
  end

  describe '#split' do
    it 'splits a string into an array of smaller strings using a string match' do
      ''.split(',').should == []
      ' '.split(',').should == [' ']
      'tim'.split(',').should == ['tim']
      'tim,morgan,rocks'.split(',').should == %w[tim morgan rocks]
      'tim morgan rocks'.split(' morgan ').should == %w[tim rocks]
    end

    it 'splits a string into an array of smaller strings using a regexp match' do
      ''.split(/,/).should == []
      ' '.split(/,/).should == [' ']
      'tim'.split(/,/).should == ['tim']
      'tim,morgan,rocks'.split(/,/).should == %w[tim morgan rocks]
      'tim     morgan rocks'.split(/\s+/).should == %w[tim morgan rocks]
      'tim morgan rocks'.split(%r{ mo[a-z]+ }).should == %w[tim rocks]
    end

    it 'only splits into the specified number of pieces' do
      'tim,morgan,rocks'.split(/,/, 1).should == ['tim,morgan,rocks']
      'tim,morgan,rocks'.split(/,/, 2).should == %w[tim morgan,rocks]
      'tim,morgan,rocks'.split(',', 2).should == %w[tim morgan,rocks]
    end

    it 'can split when the string contains a null byte' do
      "foo\nbar\0baz".split("\n").should == ['foo', "bar\0baz"]
      "foo\nbar\0baz\nbuz".split("\n").should == ['foo', "bar\0baz", 'buz']
      "foo\nbar\0baz\nbuz".split("\n", 2).should == ['foo', "bar\0baz\nbuz"]

      "foo\nbar\0baz".split(/\n/).should == ['foo', "bar\0baz"]
      "foo\nbar\0baz\nbuz".split(/\n/).should == ['foo', "bar\0baz", 'buz']
      "foo\nbar\0baz\nbuz".split(/\n/, 2).should == ['foo', "bar\0baz\nbuz"]
    end
  end

  describe '#prepend' do
    it 'coerces only strings and leaves the receiver unchanged after a failure' do
      string = +'tail'
      -> { string.prepend('head', 65) }.should raise_error(TypeError)
      -> { string.prepend('head', 'é'.encode('UTF-16LE')) }.should raise_error(Encoding::CompatibilityError)
      string.should == 'tail'
      string.encoding.should == Encoding::UTF_8

      string = 'x'.encode('US-ASCII')
      string.prepend('é'.encode('ISO-8859-1')).encoding.should == Encoding::ISO_8859_1
      string.bytes.should == [233, 120]
    end

    it 'uses live receiver bytes when coercion changes a later self operand' do
      string = +'old'
      prefix = Object.new
      prefix.define_singleton_method(:to_str) do
        GC.start
        string.replace("x\x00")
        'prefix'
      end
      string.prepend(prefix, string).should equal(string)
      string.should == "prefixx\x00x\x00"
    end

    it 'raises when coercion freezes the receiver' do
      string = +'tail'
      prefix = Object.new
      prefix.define_singleton_method(:to_str) do
        string.freeze
        ''
      end
      -> { string.prepend(prefix) }.should raise_error(FrozenError)
      string.should == 'tail'
    end
  end

  describe 'string concatenation' do
    it 'stages variadic appends until all coercion succeeds' do
      string = +'a'
      argument = Object.new
      argument.define_singleton_method(:to_str) do
        GC.start
        string.should == 'a'
        string.replace('x')
        'c'
      end
      string.concat('b', argument, string).should equal(string)
      string.should == 'xbcx'

      -> { string.concat('d', 'é'.encode('UTF-16LE')) }.should raise_error(Encoding::CompatibilityError)
      string.should == 'xbcx'
    end

    it 'appends a string to itself and checks for freezing during coercion' do
      string = +'abc'
      (string << string).should equal(string)
      string.should == 'abcabc'

      argument = Object.new
      argument.define_singleton_method(:to_str) do
        string.freeze
        'd'
      end
      -> { string << argument }.should raise_error(FrozenError)
      string.should == 'abcabc'
    end

    it 'adds to the live receiver after coercing the other string' do
      string = +'old'
      argument = Object.new
      argument.define_singleton_method(:to_str) do
        GC.start
        string.replace('new')
        '!'
      end
      (string + argument).should == 'new!'
      string.should == 'new'
    end
  end

  describe 'string repetition and padding' do
    it 'repeats live bytes after count coercion and retains the encoding' do
      string = 'old'.b
      count = Object.new
      count.define_singleton_method(:to_int) do
        GC.start
        string.replace("a\x00\xFE".b)
        3
      end
      result = string * count
      result.bytes.should == [97, 0, 254, 97, 0, 254, 97, 0, 254]
      result.encoding.should == Encoding::BINARY
      -> { 'abc' * ((1 << 63) - 1) }.should raise_error(ArgumentError, 'argument too big')
    end

    it 'pads by characters and keeps the encoding when there is no padding' do
      'x'.center(6, 'é🙂').should == 'é🙂xé🙂é'
      'x'.ljust(4, 'é🙂').should == 'xé🙂é'
      'x'.rjust(4, 'é🙂').should == 'é🙂éx'

      ascii = 'x'.encode('US-ASCII')
      %i[center ljust rjust].each { |method| ascii.public_send(method, 1, 'é').encoding.should == Encoding::US_ASCII }
    end
  end

  describe '#ljust' do
    it 'returns a padded copy using spaces to reach the desired length' do
      s = 'tim'
      s.ljust(10).should == 'tim       '
    end

    it 'returns a padded copy using the given padstr to reach the desired length' do
      s = 'tim'
      s.ljust(10, 'x').should == 'timxxxxxxx'
      s.ljust(10, 'xy').should == 'timxyxyxyx'
    end

    it 'returns an unmodified copy if the string length is already the desired length' do
      s = 'tim morgan'
      s.ljust(10).should == 'tim morgan'
      s.ljust(5).should == 'tim morgan'
      s.ljust(5, 'x').should == 'tim morgan'
    end
  end

  describe '#strip' do
    it 'returns a copy of the string with all starting and ending spaces removed' do
      ''.strip.should == ''
      ' '.strip.should == ''
      '     '.strip.should == ''
      '    foo    '.strip.should == 'foo'
      " \n  foo  \t  ".strip.should == 'foo'
    end

    it 'makes a copy of the string if no changes were made' do
      s1 = 'foo'
      s2 = s1.strip
      s1.object_id.should_not == s2
    end
  end

  describe '#setbyte' do
    it 'uses the low byte of large integers and returns the original value' do
      string = +'a'
      value = (1 << 100) + 254
      string.setbyte(0, value).should equal(value)
      string.getbyte(0).should == 254
      negative = -(1 << 100) + 255
      string.setbyte(0, negative).should equal(negative)
      string.getbyte(0).should == 255
    end

    it 'keeps the resolved offset when coercion grows the receiver' do
      string = +'ab'
      value = Object.new
      value.define_singleton_method(:to_int) do
        GC.start
        string.replace('abc')
        106
      end
      string.setbyte(-1, value).should equal(value)
      string.should == (updated_mri_strings ? 'abj' : 'ajc')
    end

    it 'leaves the new contents alone when coercion removes the resolved offset' do
      string = +'abc'
      value = Object.new
      value.define_singleton_method(:to_int) do
        string.replace('x')
        90
      end
      if updated_mri_strings
        -> { string.setbyte(2, value) }.should raise_error(IndexError)
      else
        string.setbyte(2, value).should equal(value)
      end
      string.should == 'x'
    end

    it 'raises if byte coercion freezes the receiver' do
      string = +'abc'
      value = Object.new
      value.define_singleton_method(:to_int) do
        string.freeze
        90
      end
      -> { string.setbyte(2, value) }.should raise_error(FrozenError)
      string.should == 'abc'
    end
  end

  describe '#byteslice' do
    it 'converts length even at the end and clamps a large length' do
      maximum = (1 << 63) - 1
      'abc'.byteslice(3, -1).should be_nil
      -> { 'abc'.byteslice(3, maximum + 1) }.should raise_error(RangeError)
      'abc'.byteslice(2, maximum).should == 'c'
      'abc'.byteslice(0..maximum).should == (updated_mri_strings ? 'abc' : '')
      'abc'.byteslice(1..maximum).should == 'bc'
    end

    it 'uses the current bytes after coercion and bounds a range by its original length' do
      endpoint =
        Class.new do
          def initialize(&convert)
            @convert = convert
          end

          def to_int
            @convert.call
          end

          def <=>(_)
            0
          end
        end
      string = +'ab'
      index =
        endpoint.new do
          GC.start
          string.replace('xyz')
          2
        end
      string.byteslice(index).should == 'z'

      string.replace('abc')
      last =
        endpoint.new do
          GC.start
          string.replace('z')
          -1
        end
      string.byteslice(endpoint.new { -2 }..last).should == ''
    end
  end

  describe 'regexp character offsets' do
    it 'clamps large positive positions and clears the match on a negative miss' do
      string = 'éa'
      /$/.match(string, 1 << 40).offset(0).should == [2, 2]
      /./.match(string, -3).should be_nil
      $~.should be_nil
      /./.match(string, -2)[0].should == 'é'
    end

    it 'bounds match? by character position while leaving the previous match intact' do
      string = 'éa'
      /old/.match('old')
      /\Ga/.match?(string, 1).should == true
      /$/.match?(string, 3).should == false
      string.match?(/\Ga/, -1).should == true
      :éa.match?(/\Ga/, -1).should == true
      -> { string.match?(/./, nil) }.should raise_error(TypeError)
      $~[0].should == 'old'
    end

    it 'checks the encoding of the bytes left by position coercion' do
      string = +'x'
      string.valid_encoding?.should == true
      position = Object.new
      position.define_singleton_method(:to_int) do
        GC.start
        string.replace("\xFF")
        0
      end
      -> { /./.match(string, position) }.should raise_error(ArgumentError, 'invalid byte sequence in UTF-8')
    end

    it 'reports character spans for multibyte captures and nil for unmatched captures' do
      matched = /(?<hit>🙂é)(?<missing>z)?/.match('ø🙂é')
      matched.offset(:hit).should == [1, 3]
      matched.begin(:hit).should == 1
      matched.end(:hit).should == 3
      matched.offset(:missing).should == [nil, nil]
      matched.begin(:missing).should be_nil
      matched.end(:missing).should be_nil
    end
  end

  describe 'string character search' do
    it 'converts large offsets and exposes zero-width regexp matches' do
      string = 'éa'
      string.index(//, 2).should == 2
      $~.begin(0).should == 2
      string.index(//, 1 << 40).should be_nil
      $~.should be_nil
      string.rindex(//, 1 << 40).should == 2
      $~.begin(0).should == 2
    end

    it 'uses live character boundaries after needle coercion' do
      %i[index rindex].each do |method|
        string = +'éa'
        needle = Object.new
        needle.define_singleton_method(:to_str) do
          GC.start
          string.replace('aé')
          'é'
        end
        string.public_send(method, needle, 1).should == 1
      end
    end

    it 'normalizes negative offsets against the length before coercion' do
      string = +'a'
      offset = Object.new
      offset.define_singleton_method(:to_int) do
        string.replace('aaaa')
        -2
      end
      string.index('a', offset).should be_nil
      string.replace('a')
      string.rindex('a', offset).should be_nil
    end
  end

  describe 'string byte search' do
    it 'checks character boundaries before looking at the pattern' do
      string = 'éa'
      %i[byteindex byterindex].each do |method|
        -> { string.public_send(method, //, 1) }.should raise_error(IndexError)
        -> { string.public_send(method, Object.new, 1) }.should raise_error(IndexError)
        -> { string.public_send(method, Regexp.allocate, 0) }.should raise_error(TypeError, 'uninitialized Regexp')
      end
    end

    it 'publishes zero-width regexp matches and clears an out-of-range match' do
      string = 'éa'
      string.byteindex(//, 2).should == 2
      $~[0].should == ''
      $~.begin(0).should == 1
      string.byteindex('a', 99).should be_nil
      $~.begin(0).should == 1
      string.byteindex(//, 99).should be_nil
      $~.should be_nil
      string.byterindex(//, 99).should == 3
      $~.begin(0).should == 2
    end

    it 'reads the live receiver after needle coercion shrinks it' do
      %i[byteindex byterindex].each do |method|
        string = +'éa'
        needle = Object.new
        needle.define_singleton_method(:to_str) do
          GC.start
          string.replace('x')
          'x'
        end
        string.public_send(method, needle, 2).should == (method == :byteindex ? nil : 0)
      end
    end
  end

  describe 'string partitioning' do
    it 'keeps short suffixes after a multi-byte or zero-width match' do
      'a<>z'.partition('<>').should == %w[a <> z]
      'a<>z'.partition(/<>/).should == %w[a <> z]
      'aé'.partition(/(?=é)/).should == ['a', '', 'é']
      'aé'.rpartition(/(?=é)/).should == ['a', '', 'é']
      'z'.partition('').should == ['', '', 'z']
    end

    it 'reads the receiver after coercion and returns the literal separator' do
      string = +'old'
      separator = "\0é"
      argument = Object.new
      argument.define_singleton_method(:to_str) do
        GC.start
        string.replace("a\0éz")
        separator
      end
      result = string.partition(argument)
      result.should == ['a', separator, 'z']
      result[1].should equal(separator)
    end

    it 'matches only at character boundaries and checks encoding compatibility' do
      %i[partition rpartition].each do |method|
        'é'.public_send(method, "\xA9")[1].should == ''
        -> { 'é'.public_send(method, 'é'.encode(Encoding::UTF_16LE)) }.should raise_error(Encoding::CompatibilityError)
      end
    end
  end

  describe '#scan' do
    it 'advances from the actual byte position of an empty match' do
      string = 'aéé'
      string.scan(/(?=é)/).should == ['', '']
      positions = []
      string.scan(/(?=é)/) do
        GC.start
        positions << $~.begin(0)
      end
      positions.should == [1, 2]
      $~.begin(0).should == 2
    end

    it 'preserves the current match when a block exits early' do
      ensured = false
      result =
        'abc'.scan(/./) do |letter|
          next unless letter == 'b'
          begin
            break :finished
          ensure
            GC.start
            ensured = true
          end
        end
      result.should == :finished
      ensured.should == true
      $~[0].should == 'b'
    end

    it 'preserves earlier matches and finds new matches after a same-size edit' do
      input = +'aaba'
      matches = []
      input.scan(/a/) do
        matches << $~
        input.setbyte(2, 'a'.ord) if matches.size == 2
      end
      matches.map { |match| match.begin(0) }.should == [0, 1, 2, 3]
      matches.map(&:string).should == %w[aaba aaba aaaa aaaa]
    end

    it 'rejects a resized receiver after yielding' do
      string = +'abc'
      -> { string.scan(/./) { string.replace('abcdef') } }.should raise_error(RuntimeError, 'string modified')
      string.should == 'abcdef'
    end
  end

  describe '#scrub' do
    it 'yields separate malformed chunks across collections' do
      string = +"a\xE2\x82b\xFFc"
      fragments = []
      result =
        string.scrub(nil) do |invalid|
          GC.start
          fragments << invalid.bytes
          '<>'
        end
      fragments.should == [[0xE2, 0x82], [0xFF]]
      result.should == 'a<>b<>c'
      string.valid_encoding?.should == false
    end

    it 'checks block replacements for validity and encoding compatibility' do
      string = +"x\xFF"
      -> { string.scrub { "\xFF" } }.should raise_error(ArgumentError)
      -> { string.scrub { 'é'.encode(Encoding::UTF_16LE) } }.should raise_error(Encoding::CompatibilityError)
    end

    it 'detects a resized receiver after yielding a malformed chunk' do
      string = +"x\xFFa"
      -> do
        string.scrub do
          string.replace('longer')
          '?'
        end
      end.should raise_error(RuntimeError, 'string modified')
      string.should == 'longer'
    end
  end

  describe '#scrub!' do
    it 'returns a valid frozen receiver and propagates checked block exits' do
      valid = 'text'.freeze
      valid.scrub!.should equal(valid)

      string = +"a\xFFb"
      ensured = false
      result =
        catch(:done) do
          string.scrub! do
            begin
              GC.start
              throw :done, :scrub_exit
            ensure
              ensured = true
            end
          end
        end
      result.should == :scrub_exit
      ensured.should == true
      string.bytes.should == [97, 255, 98]
    end

    it 'checks for a frozen receiver before installing the repaired bytes' do
      string = +"a\xFFb"
      -> do
        string.scrub! do
          string.freeze
          '?'
        end
      end.should raise_error(FrozenError)
      string.bytes.should == [97, 255, 98]
    end
  end

  describe '#append_as_bytes' do
    it 'stages repeated receiver arguments with embedded null bytes' do
      string = "a\0b".b
      string.append_as_bytes(string, -(1 << 100) - 1, string).should equal(string)
      string.bytes.should == [97, 0, 98, 97, 0, 98, 255, 97, 0, 98]
      string.encoding.should == Encoding::BINARY
    end

    it 'preserves the original bytes when a later argument has the wrong type' do
      string = +'start'
      -> { string.append_as_bytes('prep', Object.new) }.should raise_error(TypeError)
      string.should == 'start'
    end
  end

  describe '#insert' do
    it 'uses the live receiver after coercion even when inserting it into itself' do
      string = +'aé'
      index = Object.new
      index.define_singleton_method(:to_int) do
        string.replace('cdé')
        -2
      end
      value = Object.new
      value.define_singleton_method(:to_str) do
        raise 'expected index coercion first' unless string == 'cdé'
        GC.start
        string.replace("é\0🙂")
      end
      string.insert(index, value).should equal(string)
      string.should == "é\0é\0🙂🙂"
    end

    it 'rejects out-of-range byte and character indices for empty insertions' do
      -> { (+'abc').insert(4, '') }.should raise_error(IndexError, 'index 4 out of string')
      -> { (+'é🙂').insert(-4, '') }.should raise_error(IndexError, 'index -3 out of string')
    end

    it 'converts the replacement before checking whether the receiver is frozen' do
      string = 'abc'.freeze
      value = Object.new
      value.define_singleton_method(:to_str) { raise ArgumentError, 'replacement conversion' }
      -> { string.insert(1, value) }.should raise_error(ArgumentError, 'replacement conversion')

      string = +'abc'
      value.define_singleton_method(:to_str) do
        string.freeze
        ''
      end
      -> { string.insert(1, value) }.should raise_error(FrozenError)
      string.should == 'abc'
    end
  end

  describe '#bytesplice' do
    it 'supports open ranges and clamps oversized lengths' do
      string = +'abc'
      string.bytesplice(..0, 'XYZ', 1..).should equal(string)
      string.should == 'YZbc'
      string.bytesplice(2, (1 << 63) - 1, '!', 0, (1 << 63) - 1).should == 'YZ!'
    end

    it 'copies bytes before replacing an overlapping source in the same string' do
      string = +"a\x00bc"
      string.bytesplice(1, 2, string, 0, 3).should equal(string)
      string.bytes.should == [97, 97, 0, 98, 99]
    end

    it 'can delete every byte using an empty slice of the receiver' do
      string = +"a\x00bc"
      string.bytesplice(0, string.bytesize, string, 1, 0).should equal(string)
      string.should == ''
      string.encoding.should == Encoding::UTF_8
      (string << 'z').should == 'z'
    end

    it 'checks frozen state after coercion before committing the new bytes' do
      string = +'xyz'
      replacement = Object.new
      replacement.define_singleton_method(:to_str) do
        string.freeze
        'z'
      end
      -> { string.bytesplice(1, 1, replacement) }.should raise_error(FrozenError)
      string.should == 'xyz'
    end

    it 'checks live bounds after replacement coercion changes the receiver' do
      string = +'abc'
      replacement = Object.new
      replacement.define_singleton_method(:to_str) do
        GC.start
        string.replace('x')
        'Z'
      end
      -> { string.bytesplice(2, 0, replacement) }.should raise_error(IndexError, 'index 2 out of string')
      string.should == 'x'
    end
  end

  describe 'prefix and suffix deletion' do
    it 'returns a base String without invoking duplication hooks on a miss' do
      subclass =
        Class.new(String) do
          def initialize_dup(_)
            raise 'unexpected duplication hook'
          end
        end
      string = subclass.new('unchanged')
      %i[delete_prefix delete_suffix].each do |method|
        copy = string.public_send(method, 'absent')
        copy.should be_an_instance_of(String)
        copy.should == string
        copy.should_not equal(string)
      end
    end

    it 'reports only the deletion when coercion changes the receiver' do
      %i[delete_prefix! delete_suffix!].each do |method|
        string = +'old'
        affix = Object.new
        affix.define_singleton_method(:to_str) do
          GC.start
          string.replace('new')
          'absent'
        end
        string.public_send(method, affix).should be_nil
        string.should == 'new'
      end
    end

    it 'raises if coercion freezes the receiver before a deletion' do
      %i[delete_prefix! delete_suffix!].each do |method|
        string = +'delete'
        affix = Object.new
        affix.define_singleton_method(:to_str) do
          string.freeze
          'delete'
        end
        -> { string.public_send(method, affix) }.should raise_error(FrozenError)
        string.should == 'delete'
      end
    end
  end

  describe '#chomp' do
    it 'does not read out of bounds' do
      "\n".chomp.should == ''
    end

    it 'honors nil and paragraph mode in the default record separator' do
      verbose, $VERBOSE = $VERBOSE, nil
      previous = $/
      $/ = nil
      "line\r\n".chomp.should == "line\r\n"
      $/ = ''
      "line\r\n\n".encode('UTF-16LE').chomp.should == 'line'.encode('UTF-16LE')
      "line\r".chomp.should == "line\r"
    ensure
      $/ = previous
      $VERBOSE = verbose
    end

    it 'removes only the supplied custom separator' do
      "line\rEND".chomp('END').should == "line\r"
      "line\r".chomp('END').should == "line\r"
    end

    it 'reads the string after coercing the separator' do
      string = +'old!'
      separator = Object.new
      separator.define_singleton_method(:to_str) do
        GC.start
        string.replace('new!')
        '!'
      end
      string.chomp(separator).should == 'new'
      string.should == 'new!'
    end
  end

  describe '#chomp!' do
    it 'does not read out of bounds' do
      "\n".dup.chomp!.should == ''
    end

    it 'raises if separator coercion freezes the string before an edit' do
      string = +'line!'
      separator = Object.new
      separator.define_singleton_method(:to_str) do
        string.freeze
        '!'
      end
      -> { string.chomp!(separator) }.should raise_error(FrozenError)
      string.should == 'line!'
    end
  end

  describe '#chop' do
    it 'returns a new copy of the string with the last character removed' do
      'foo!'.encode('us-ascii').chop.should == 'foo'
      'foo!'.encode('ascii-8bit').chop.should == 'foo'
      ''.encode('us-ascii').chop.should == ''
      ''.encode('ascii-8bit').chop.should == ''
      'foo🐮'.encode('utf-8').chop.should == 'foo'
      '🐮'.encode('utf-8').chop.should == ''
      ''.encode('utf-8').chop.should == ''
    end
  end

  describe '#chop!' do
    it 'recomputes encoding validity after removing an invalid final byte' do
      ['x', ''].each do |prefix|
        string = prefix + "\xFF"
        string.valid_encoding?.should == false
        string.chop!.should equal(string)
        string.should == prefix
        string.valid_encoding?.should == true
      end
    end

    # Test Utf32LeEncodingObject::prev_char method
    describe 'UTF-32LE' do
      it 'removes the last character' do
        s = 'foo!'.encode('UTF-32LE')
        s.chop!
        s.should == 'foo'.encode('UTF-32LE')

        s = ''.encode('UTF-32LE')
        s.chop!
        s.should == ''.encode('UTF-32LE')

        s = "\x00\x00\x00".dup.force_encoding('UTF-32LE') # incorrect binary representation - it should take 4 bytes, not 3
        s.chop!
        s.should == ''.encode('UTF-32LE')

        s = "\x00\x00\x00\x00\x00\xD8\x00\x00".dup.force_encoding('UTF-32LE') # incorrect codepoint 0xD800 - it isn't supported
        s.chop!
        s.should == "\u0000".encode('UTF-32LE')
      end
    end

    # Test Utf32BeEncodingObject::prev_char method
    describe 'UTF-32BE' do
      it 'removes the last character' do
        s = 'foo!'.encode('UTF-32BE')
        s.chop!
        s.should == 'foo'.encode('UTF-32BE')

        s = ''.encode('UTF-32BE')
        s.chop!
        s.should == ''.encode('UTF-32BE')

        s = "\x00\x00\x00".dup.force_encoding('UTF-32BE') # incorrect binary representation - it should take 4 bytes, not 3
        s.chop!
        s.should == ''.encode('UTF-32BE')

        s = "\x00\x00\x00\x00\x00\x00\xD8\x00".dup.force_encoding('UTF-32BE') # incorrect codepoint 0xD800 - it isn't supported
        s.chop!
        s.should == "\u0000".encode('UTF-32BE')
      end
    end

    # Test Utf16LeEncodingObject::prev_char method
    describe 'UTF-16LE' do
      it 'removes the last character' do
        s = 'foo!'.encode('UTF-16LE')
        s.chop!
        s.should == 'foo'.encode('UTF-16LE')

        s = ''.encode('UTF-16LE')
        s.chop!
        s.should == ''.encode('UTF-16LE')

        s = "foo\uD7FF".encode('UTF-16LE') # \uD7FF - single code unit character
        s.chop!
        s.should == 'foo'.encode('UTF-16LE')

        s = "foo\u{10FFFF}".encode('UTF-16LE') # \u10FFFF - 2 code units character
        s.chop!
        s.should == 'foo'.encode('UTF-16LE')

        # FIXME
        # s = 'foo'.encode('UTF-16LE') + "\xFF".dup.force_encoding('UTF-16LE') # incorrect 1-byte sequence
        # s.chop!
        # s.bytes.should == 'foo'.encode('UTF-16LE').bytes

        # FIXME
        # s = 'foo'.encode('UTF-16LE') + "\x00\xD8\x00".dup.force_encoding('UTF-16LE') # incorrect 3-byte sequence
        # s.chop!
        # s.should == 'foo'.encode('UTF-16LE') + "\x00\xD8".dup.force_encoding('UTF-16LE')

        # incorrect sequence: the second code unit - DC00-1 - within D800-DFFF
        s = 'foo'.encode('UTF-16LE') + "\x00\xD8\xFF\xDB".dup.force_encoding('UTF-16LE')
        s.chop!
        s.should == 'foo'.encode('UTF-16LE') + "\x00\xD8".dup.force_encoding('UTF-16LE')

        # FIXME
        # incorrect sequence: the first code unit - DBFF+1 - within D800-DFFF
        # s = 'foo'.encode('UTF-16LE') + "\x00\xDC\x00\xDC".dup.force_encoding('UTF-16LE')
        # s.chop!
        # s.should == 'foo'.encode('UTF-16LE')
      end
    end
  end

  describe '#downcase' do
    it 'returns a copy of the string with all characters lower-cased' do
      'FoObAr'.downcase.should == 'foobar'
    end
  end

  describe '#upcase' do
    it 'returns a copy of the string with all characters upper-cased' do
      'FoObAr'.upcase.should == 'FOOBAR'
    end
  end

  describe 'subclass' do
    class NegativeString < String
      def initialize(s)
        super('not ' + s)
        @bar = 'bar'
      end
      attr_reader :bar
    end

    it 'works' do
      s = NegativeString.new('foo')
      s.should == 'not foo'
      s.bar.should == 'bar'
    end
  end

  describe '#reverse' do
    specify do
      ''.reverse.should == ''
      't'.reverse.should == 't'
      'tim'.reverse.should == 'mit'
    end

    it 'preserves UTF-16 codepoints and embedded null bytes' do
      string = "A\0🙂é".encode(Encoding::UTF_16LE)
      reversed = string.reverse
      reversed.encoding.should == Encoding::UTF_16LE
      reversed.encode(Encoding::UTF_8).should == "é🙂\0A"
      string.encode(Encoding::UTF_8).should == "A\0🙂é"
    end
  end

  describe '#reverse!' do
    it 'recomputes cached validity when reversing makes UTF-8 valid' do
      string = "\xA9\xC3".dup
      string.valid_encoding?.should == false
      string.reverse!.should equal(string)
      string.should == 'é'
      string.valid_encoding?.should == true
    end
  end

  describe '#include?' do
    it 'works on strings containing null character' do
      "foo\x00bar".include?('bar').should == true
      'foo'.include?("foo\x00bar").should == false
    end
  end

  describe '#unpack' do
    it 'works with "i" directive' do
      "\x01\x00\x00\x00\x02\x00\x00\x00".unpack('ii').should == [1, 2]
    end

    it 'returns nil if the string is not long enough' do
      ''.unpack('ii').should == [nil, nil]
    end
  end

  describe '#tr' do
    it 'can replace all chars' do
      'tim'.tr('a-z', '').should == ''
    end
  end

  describe 'magic comments' do
    it 'returns ASCII-8BIT for binary magic comment with UTF-8 in source' do
      ruby_exe(<<~'RUBY').should == "ASCII-8BIT\n"
        # -*- encoding: binary -*-

        puts "😊".encoding
      RUBY
    end

    it 'ignores an encoding label outside the file header' do
      ruby_exe(<<~'RUBY').should == "UTF-8\n"
        # frozen_string_literal: true
        # encoding::
        puts __ENCODING__.name
      RUBY
    end
  end

  describe 'Shift_JIS' do
    it 'returns a code representation of a string' do
      # tests EncodingObject::append_escaped_char
      # ascii, single-byte halfwid-katakana, and two-byte
      "foo\xA1\xc4\xDF\x81\x77\xe9\xF0".force_encoding('shift_jis').inspect.should ==
        '"foo\xA1\xC4\xDF\x{8177}\x{E9F0}"'
    end

    # Test ShiftJisEncoding::prev_char method
    it 'chops the last char of an empty string' do
      # empty string case
      s = ''.encode('Shift_JIS')
      s.chop!
      s.should == ''.encode('Shift_JIS')
    end

    it 'chops the last char of a string' do
      # single-byte char
      s = "foo\xA1".force_encoding('Shift_JIS')
      s.chop!
      s.should == 'foo'.encode('Shift_JIS')

      # two-byte char removal
      s = "foo\x81\x77".force_encoding('Shift_JIS')
      s.chop!
      s.should == 'foo'.encode('Shift_JIS')
    end
  end

  describe 'EUC_JP' do
    it 'returns a code representation of a string' do
      # tests EncodingObject::append_escaped_char
      "foo\xAa\xBb\xA1\xA1\xFE\xfe".force_encoding('eucjp').inspect.should == '"foo\x{AABB}\x{A1A1}\x{FEFE}"'
      # two byte
      "\x8E\xA1\x8E\xFE".force_encoding('eucjp').inspect.should == '"\x{8EA1}\x{8EFE}"'
      # triple byte
      "\x8F\xA1\xA1\x8F\xFE\xFE".force_encoding('eucjp').inspect.should == '"\x{8FA1A1}\x{8FFEFE}"'
      # passes through invalid codepoints
      "\xff\x80\x90".force_encoding('eucjp').inspect.should == '"\xFF\x80\x90"'
    end

    # Test EucJpEncoding::prev_char method
    it 'chops the last char of an empty string' do
      # empty string case
      s = ''.dup.force_encoding('EUCJP')
      s.chop!
      s.should == ''.dup.force_encoding('EUCJP')
    end

    it 'chops the last char of a string with single-byte final char' do
      # single-byte char
      s = "foo\x77".dup.force_encoding('EUCJP')
      s.chop!
      s.should == 'foo'.dup.force_encoding('EUCJP')
    end

    it 'chops the last char of a string with two-byte final char' do
      # two-byte char removal
      s = "foo\xA1\xA1".dup.force_encoding('EUCJP')
      s.chop!
      s.should == 'foo'.dup.force_encoding('EUCJP')

      # two-byte char removal (8E lead)
      s = "foo\x8E\xA1".dup.force_encoding('EUCJP')
      s.chop!
      s.should == 'foo'.dup.force_encoding('EUCJP')
    end

    it 'chops the last char of a string with three-byte final char' do
      # three-byte char removal (8E lead)
      s = "foo\x8F\xA1\xA2".dup.force_encoding('EUCJP')
      s.chop!
      s.should == 'foo'.dup.force_encoding('EUCJP')
    end
  end

  describe '#each_line' do
    it 'can save keyword arguments' do
      'aXbXc'.each_line('X').to_a.should == %w[aX bX c]
      'aXbXc'.each_line('X', chomp: true).to_a.should == %w[a b c]
      "a\nb\nc".each_line(chomp: true).to_a.should == %w[a b c]
    end
  end

  describe 'line continuation' do
    it 'works' do
      s =
        'foo' \
          'bar'
      s.should == 'foobar'

      s =
        'foo' \
          "bar#{1 + 1}"
      s.should == 'foobar2'

      s =
        "foo#{1 + 1}" \
          "bar#{1 + 1}"
      s.should == 'foo2bar2'

      s =
        "foo#{1 + 1}" \
          'bar'
      s.should == 'foo2bar'

      s =
        'foo' \
          'bar' \
          'baz'
      s.should == 'foobarbaz'
    end
  end

  describe 'trigraph' do
    it 'does not produce a compiler error' do
      s = '??!'
      s.size.should == 3
    end
  end
end

describe 'String#unpack' do
  it 'reports MRI movement errors' do
    -> { 'abc'.unpack('X4') }.should raise_error(ArgumentError, 'X outside of string')
    -> { 'abc'.unpack('x4') }.should raise_error(ArgumentError, 'x outside of string')
    -> { 'abc'.unpack('@4') }.should raise_error(ArgumentError, '@ outside of string')
  end

  it 'rejects truncated strict base64' do
    -> { 'aGVsbG8'.unpack('m0') }.should raise_error(ArgumentError, 'invalid base64')
    'aGVsbG8='.unpack1('m0').should == 'hello'
  end

  it 'sign-extends and boxes 64-bit integers' do
    ("\xff" * 16).b.unpack('q Q').should == [-1, 18_446_744_073_709_551_615]
    "\x80\x00\x00\x00\x00\x00\x00\x00".b.unpack1('q>').should == -9_223_372_036_854_775_808
    [2**70].pack('w').unpack1('w').should == 2**70
  end
end

describe 'String#crypt deprecation' do
  it 'warns when deprecation warnings are enabled' do
    ruby_version_is ''...'4.1' do
      -> { 'abc'.crypt('ab') }.should_not complain
    end
    ruby_version_is '4.1' do
      -> { 'abc'.crypt('ab') }.should complain(/String#crypt is deprecated/)
    end
  end
end
