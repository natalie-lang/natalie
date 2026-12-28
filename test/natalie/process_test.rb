require_relative '../spec_helper'
require 'tmpdir'

describe 'Process' do
  it 'preserves the original program name after $0 changes' do
    original = $0
    $0 = 'renamed'
    Process.argv0.should.equal?(original)
  ensure
    $0 = original
  end

  it 'rejects embedded null bytes in user and group names' do
    name = "natalie-test-nonexistent\0suffix"
    -> { Process.uid = name }.should raise_error(ArgumentError, 'string contains null byte')
    -> { Process.gid = name }.should raise_error(ArgumentError, 'string contains null byte')
  end

  describe '.spawn' do
    it 'appends both output streams to one file relative to the caller directory' do
      Dir.mktmpdir('natalie-spawn') do |directory|
        child = File.join(directory, 'child')
        Dir.mkdir(child)
        File.write(File.join(child, 'marker'), '')
        Dir.chdir(directory) do
          File.write('spawn.log', 'prefix')
          pid =
            Process.spawn(
              '/bin/sh',
              '-c',
              'test -f marker || exit 1; printf out; printf err >&2',
              %i[out err] => %w[spawn.log a],
              :chdir => child,
            )
          Process.wait(pid)
          $?.success?.should == true
          File.read('spawn.log').should == 'prefixouterr'
        end
      end
    end
  end

  describe '.setproctitle' do
    it 'returns the converted title without changing the program name, arguments or environment' do
      original = [$0.dup, ARGV.map(&:dup), ENV.to_h]
      title = 'worker 100% ' * 10
      object = mock('title')
      object.should_receive(:to_str).and_return(title)
      Process.setproctitle(object).should equal(title)
      Process.setproctitle('worker').should == 'worker'
      [$0, ARGV, ENV.to_h].should == original
    end

    it 'rejects non-strings and embedded null bytes' do
      -> { Process.setproctitle(42) }.should raise_error(TypeError)
      -> { Process.setproctitle("a\0b") }.should raise_error(ArgumentError, 'string contains null byte')
    end

    it 'checks whole characters for nulls in wide encodings' do
      title = 'abc'.encode('UTF-16LE')
      Process.setproctitle(title).should equal(title)
      invalid = "a\0b".encode('UTF-32BE')
      -> { Process.setproctitle(invalid) }.should raise_error(ArgumentError, 'string contains null char')
    end
  end

  describe '.maxgroups=' do
    before :all do
      @original_maxgroups = Process.maxgroups
    end

    after :all do
      Process.maxgroups = @original_maxgroups
    end

    it 'needs an integer' do
      -> { Process.maxgroups = 'abc' }.should raise_error(TypeError, 'no implicit conversion of String into Integer')
    end

    it 'needs a positive value' do
      -> { Process.maxgroups = -1 }.should raise_error(ArgumentError, 'maxgroups -1 should be positive')

      -> { Process.maxgroups = 0 }.should raise_error(ArgumentError, 'maxgroups 0 should be positive')
    end

    it 'converts values using to_int' do
      maxgroups = mock('to_int')
      maxgroups.should_receive(:to_int).and_return(16)
      Process.maxgroups = maxgroups
      Process.maxgroups.should == 16
    end

    it 'uses the return value of to_int in the error message' do
      maxgroups = mock('to_int')
      maxgroups.should_receive(:to_int).and_return(-1)
      -> { Process.maxgroups = maxgroups }.should raise_error(ArgumentError, 'maxgroups -1 should be positive')
    end

    guard -> { File.readable?('/proc/sys/kernel/ngroups_max') } do
      it 'truncates the argument to the actual maxgroups value' do
        actual_maxgroups = Integer(File.read('/proc/sys/kernel/ngroups_max'))
        Process.maxgroups = actual_maxgroups + 1
        Process.maxgroups.should == actual_maxgroups
      end
    end
  end

  describe '.ppid' do
    before :each do
      @file = tmp('ppid')
      @exe = tmp('exe')
      @natalie = ENV.fetch('NAT_BINARY', 'bin/natalie') # Force to use Natalie, not MRI, in the subprocess
    end

    after :each do
      rm_r @file, @exe, "#{@exe}.dSYM"
    end

    it 'returns the main Natalie process' do
      pid = spawn(@natalie, '-e', "File.open(#{@file.dump}, 'w') { |f| f.puts(Process.ppid) }")
      Process.wait(pid)
      $?.exitstatus.should == 0
      File.read(@file).chomp.to_i.should == pid
    end

    it 'returns this process if we create an executable' do
      pid = spawn(@natalie, '-c', @exe, '-e', "File.open(#{@file.dump}, 'w') { |f| f.puts(Process.ppid) }")
      Process.wait(pid)
      $?.exitstatus.should == 0

      pid = spawn(@exe)
      Process.wait(pid)
      $?.exitstatus.should == 0
      File.read(@file).chomp.to_i.should == Process.pid
    end
  end
end
