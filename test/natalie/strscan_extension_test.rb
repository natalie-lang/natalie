# skip-ruby

require_relative '../spec_helper'
require 'strscan'

describe 'native StringScanner' do
  it 'keeps the subject and most recent Regexp live across collection' do
    scanner =
      Fiber
        .new do
          scanner = StringScanner.new(String.new('été 42'))
          scanner.scan(Regexp.new('(?<word>\\p{L}+)'))
          scanner
        end
        .resume
    GC.start
    scanner[:word].should == 'été'
    scanner.post_match.should == ' 42'
  end

  it 'limits charpos to the current string when it shrinks' do
    string = 'a' * 200
    scanner = StringScanner.new(string)
    scanner.terminate
    string.replace('é')
    scanner.pos.should == 200
    scanner.charpos.should == 1
  end
end
