require_relative '../spec_helper'

require 'tmpdir'

describe 'Dir' do
  it 'transcodes representable filenames and preserves the others' do
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, '家'), '')
      File.write(File.join(dir, '😀'), '')
      original = Encoding.default_internal
      begin
        Encoding.default_internal = Encoding::EUC_KR
        names = Dir.children(dir, encoding: 'UTF-8')
        names.should.include?('家'.encode(Encoding::EUC_KR))
        names.should.include?('😀')
      ensure
        Encoding.default_internal = original
      end
    end
  end

  it 'expands nested braces around recursive globs' do
    base = File.expand_path('../support/dir_test', __dir__)
    Dir.glob('{**{,/*/**}/*.txt}', base: base).should == %w[bar.txt foo.txt]
  end

  describe '.chdir' do
    it 'Changes the directory back when using throw/catch' do
      cwd_before = Dir.pwd
      cwd_in_block = nil
      catch(:foo) do
        Dir.chdir(__dir__) do
          cwd_in_block = Dir.pwd
          throw :foo
        end
      end
      cwd_in_block.should == __dir__
      Dir.pwd.should == cwd_before
    end
  end

  describe '.each_child' do
    it 'raises an error if given a bad path' do
      -> { Dir.each_child('this_directory_does_not_exist') {} }.should raise_error(SystemCallError)
    end

    it 'yields each entry in the named directory except . and ..' do
      entries = []
      Dir.each_child(File.expand_path('../support/dir_test', __dir__)) { |entry| entries << entry }
      entries.sort.should == %w[bar.txt foo.txt]
    end

    it 'returns an Enumerator when no block is given' do
      dir = Dir.each_child(File.expand_path('../support/dir_test', __dir__))
      dir.should be_an_instance_of(Enumerator)
      dir.to_a.sort.should == %w[bar.txt foo.txt]
    end
  end

  describe '.pwd' do
    it 'returns the current working directory' do
      Dir.pwd.should == File.expand_path('../..', __dir__)
    end
  end

  describe '.glob' do
    it 'keeps pattern order and repeated matches with and without a block' do
      base = File.expand_path('../support/dir_test', __dir__)
      patterns = %w[foo* *.txt]
      expected = %w[foo.txt bar.txt foo.txt]

      Dir.glob(patterns, base:).should == expected
      matches = []
      Dir.glob(patterns, base:) { |path| matches << path }.should == nil
      matches.should == expected
    end

    it 'does not read subdirectories for a single-component pattern' do
      base = File.expand_path('../support', __dir__)
      Dir.should_receive(:children).with(base).once.and_return(%w[dir_test file.txt]) if RUBY_ENGINE == 'natalie'
      Dir.glob('file.*', base:).should == ['file.txt']
    end

    it 'only reads the directory named by a literal prefix' do
      base = File.expand_path('../support', __dir__)
      if RUBY_ENGINE == 'natalie'
        Dir.should_receive(:children).with(File.join(base, 'dir_test')).once.and_return(%w[bar.txt foo.txt])
      end
      Dir.glob('dir_test/**/*.txt', base:).should == %w[dir_test/bar.txt dir_test/foo.txt]
    end

    it 'handles empty, reversed and malformed character classes without raising regexp errors' do
      base = File.expand_path('../support/dir_test', __dir__)
      Dir.glob('[!]*.txt', base:).should == %w[bar.txt foo.txt]
      Dir.glob('[f-b]*.txt', base:).should == %w[bar.txt foo.txt]
      Dir.glob('[foo.txt', base:).should == []
    end

    it 'keeps nested and recursive matches when limiting traversal' do
      base = File.expand_path('../support', __dir__)
      Dir.glob('dir_test/*.txt', base:).should == %w[dir_test/bar.txt dir_test/foo.txt]
      Dir.glob('**/foo.txt', base:).should include('dir_test/foo.txt')
    end

    it 'works with absolute paths' do
      root = File.expand_path('../support', __dir__)
      pattern = File.join(root, '*.txt')
      names = %w[file.txt large_text.txt large_zlib_input.txt].map { |n| File.join(root, n) }
      Dir[pattern].sort.should == names
    end
  end
end

describe '__dir__' do
  it 'returns the directory containing the source file' do
    __dir__.should =~ %r{test/natalie$}
  end

  it 'does not get confused by requiring another file' do
    true.should == true # some expression to cache Transform @file
    require('optparse')
    __dir__.should =~ %r{test/natalie$}
  end
end

describe 'Dir.home' do
  it 'rejects a username containing a null byte' do
    -> { Dir.home("root\0suffix") }.should raise_error(ArgumentError, 'string contains null byte')
  end
end
