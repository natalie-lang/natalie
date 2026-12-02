require_relative '../spec_helper'

describe 'Kernel#spawn' do
  it 'runs a shell builtin in a command string' do
    pid = spawn('exit 42')
    Process.wait(pid)
    $?.exitstatus.should == 42
  end

  it 'accepts an env hash' do
    temp = Tempfile.create('spawn_output')
    temp.close
    ENV['PARENT'] = 'parent'
    pid = spawn({ 'FOO' => 'BAR' }, 'bash', '-c', "echo \"$FOO $PARENT\" > #{temp.path}")
    Process.wait(pid)
    File.read(temp.path).should == "BAR parent\n"
  end
end
