require_relative '../spec_helper'
require 'pathname'

describe 'Pathname.pwd' do
  it 'returns the current working directory' do
    Pathname.pwd.should == Pathname.getwd
    NATFIXME 'Pathname#eql? with a String argument', exception: SpecFailedException do
      Pathname.pwd.should.eql?(Dir.getwd)
    end
  end
end

describe 'Pathname.getwd' do
  it 'is an alias for Pathname.pwd' do
    Pathname.getwd.should == Pathname.pwd
  end
end

describe 'Pathname file operations' do
  it 'resolves a child without changing the base path' do
    root = Pathname.new(__dir__)
    child = root.join('..', 'support', 'file.txt').expand_path
    root.to_s.should == __dir__
    child.parent.should == root.parent.join('support')
    child.dirname.should == child.parent
    child.basename.to_s.should == 'file.txt'
    child.exist?.should == true
    child.file?.should == true
    child.parent.directory?.should == true
    child.size.should == child.read.bytesize
    child.relative_path_from(root).to_s.should == '../support/file.txt'
    child.relative_path_from(child).to_s.should == '.'
    child.stat.size.should == child.size
    child.open('r') { |io| io.read }.should == child.read
    child.sub(/txt$/, 'rb').basename.to_s.should == 'file.rb'
  end
end
