# skip-ruby

require_relative '../spec_helper'
require 'tmpdir'

TMPDIR = Dir.tmpdir

describe '-W' do
  it 'sets the warning level before executing the script' do
    ruby_exe('p $VERBOSE', options: '-W0').should == "nil\n"
    ruby_exe('p $VERBOSE', options: '-W1').should == "false\n"
    ruby_exe('p $VERBOSE', options: '-W2').should == "true\n"
  end
end

describe '-d' do
  specify '-d {p1,p2,p3,p4}' do
    %w[p1 p2 p3 p4].each do |pass|
      ruby_exe('puts "hello world"', options: "-d #{pass}").should =~ /0 push_self.*send :puts to self/m
    end
  end

  specify '-d code' do
    ruby_exe('puts "hello world"', options: '-d code').should =~
      /int main\(int argc, char \*argv\[\]\)|define .*@nat_llvm_eval\(/
  end

  specify '-d cc-cmd' do
    cc = ENV['CC'] || 'cc'
    out = ruby_exe('puts "hello world"', options: '-d cc-cmd')
    out.should include(cc)
    out.should include("-o #{TMPDIR}")
  end
end

describe '--keep-source' do
  it 'prints the temporary generated source file path' do
    output = ruby_exe('puts "hello world"', options: '--keep-source')
    output.should =~ /^source file path is: #{Regexp.escape(File.join(TMPDIR, ''))}.*\.ll$/
  end
end

describe '--profile-app' do
  it 'outputs a profile' do
    out = ruby_exe('puts "hello world"', options: '--profile-app')
    path = out.match(/Profile path: (.*profile-\d+\.json)/)[1]
    File.read(path).size.should > 0
    File.unlink(path)
  end
end

describe '--print-objects' do
  it 'prints objects allocated' do
    out = ruby_exe('puts "hello world"', args: '2>&1', options: '--print-objects')
    out.should =~ /<StringObject 0x[a-z0-9]+ string="hello world">/
    out.should =~ /Total allocations: \d+/
  end
end
