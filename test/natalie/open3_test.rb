require 'io/nonblock'
require 'open3'
require 'stringio'
require_relative '../spec_helper'

describe 'Open3' do
  it 'captures stdout and stderr while sending input and collects the exit status' do
    input = 'input' * 32_768
    chunk = 'e' * 1024
    command = 'i=0; while [ "$i" -lt 160 ]; do printf %s "$1" >&2; i=$((i+1)); done; cat; exit 7'
    out, err, status = Open3.capture3('/bin/sh', '-c', command, 'sh', chunk, stdin_data: input)
    out.should == input
    err.should == chunk * 160
    status.exitstatus.should == 7
  end

  it 'captures both output streams in order in binary mode' do
    input = StringIO.new("a\xFF".b)
    command = 'printf %s "$NATALIE_OPEN3_TEST"; cat >&2; printf %s done'
    out, status = Open3.capture2e({ 'NATALIE_OPEN3_TEST' => 'start' }, command, stdin_data: input, binmode: true)
    out.should == "starta\xFFdone".b
    out.encoding.should == Encoding::BINARY
    status.should.success?
  end

  it 'connects a pipeline and returns a status for each command' do
    Open3.pipeline_rw(['/bin/cat'], %w[/usr/bin/tr a-z A-Z]) do |input, output, waiters|
      input.write('pipeline')
      input.close
      output.read.should == 'PIPELINE'
      waiters.map { |waiter| waiter.value.exitstatus }.should == [0, 0]
    end
  end
end

describe 'Process.spawn descriptor redirection' do
  it 'reads from an original parent descriptor when an earlier action replaces it' do
    IO.pipe do |first_read, first_write|
      IO.pipe do |second_read, second_write|
        # The pipe writer remains available as a source even after the first
        # action replaces its descriptor in the child.
        command =
          ruby_cmd("IO.for_fd(#{first_write.fileno}).write('first'); IO.for_fd(#{second_write.fileno}).write('second')")
        pid = Process.spawn(command, first_write => second_write, second_write => first_write)
        first_write.close
        second_write.close
        first_read.read.should == 'second'
        second_read.read.should == 'first'
        Process.detach(pid).value.should.success?
      end
    end
  end

  it 'sets the redirected standard stream to blocking mode' do
    IO.pipe do |reader, writer|
      reader.nonblock = true
      writer.nonblock = true
      pid = Process.spawn('/bin/sh', '-c', 'printf output', out: writer)
      writer.nonblock?.should == false
      reader.nonblock?.should == true
      writer.close
      reader.read.should == 'output'
      Process.detach(pid).value.should.success?
    end
  end

  it 'rejects duplicate destinations in grouped redirects' do
    -> { Process.spawn('/bin/true', %i[out err] => STDOUT, :err => STDERR) }.should raise_error(ArgumentError)
  end
end
