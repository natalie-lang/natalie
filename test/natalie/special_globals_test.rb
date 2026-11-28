require_relative '../spec_helper'
require_relative '../support/nat_binary'

describe 'special globals' do
  it 'stores a coerced line number only after its write hook succeeds' do
    original = $.
    number = Object.new
    def number.to_int
      GC.start
      17
    end
    $. = number
    $..should == 17

    rejected = Object.new
    def rejected.to_int
      GC.start
      raise 'line number rejected'
    end
    -> { $. = rejected }.should raise_error(RuntimeError, 'line number rejected')
    $..should == 17
  ensure
    $. = original
  end

  it 'preserves read-only status through an alias of the process ID' do
    alias $special_globals_pid $$
    $special_globals_pid.should == Process.pid
    -> { $special_globals_pid = 123 }.should raise_error(NameError, /read-only variable/)
    $special_globals_pid.should == Process.pid
  end

  it 'reads the child PID after the parent has read its own PID' do
    parent_pid = $$
    child_pid = fork { exit!($$ == Process.pid && $$ != parent_pid ? 0 : 1) }
    Process.wait(child_pid)
    $?.exitstatus.should == 0
    $$.should == parent_pid
  end

  describe '$0' do
    it 'returns the path to the initial ruby script executed/compiled' do
      `#{NAT_BINARY} test/support/dollar_zero.rb`.strip.should == '"test/support/dollar_zero.rb"'
      `#{NAT_BINARY} -c test/tmp/dollar_zero test/support/dollar_zero.rb`
      `test/tmp/dollar_zero`.strip.should == '"test/support/dollar_zero.rb"'
    end

    it 'is aliased as $PROGRAM_NAME' do
      $PROGRAM_NAME.should equal($0)
    end
  end

  describe '$exe' do
    it 'returns the path to the compiled binary exe' do
      `#{NAT_BINARY} test/support/dollar_exe.rb`.strip.should =~ /natalie/ # usually something like: /tmp/natalie20210119-2242842-eystnh
      `#{NAT_BINARY} -c test/tmp/dollar_exe test/support/dollar_exe.rb`
      `test/tmp/dollar_exe`.strip.should == '"test/tmp/dollar_exe"'
    end
  end

  describe '$>' do
    it 'returns $stdout' do
      $>.should == $stdout
    end

    it 'points to $stdout even if $stdout is changed' do
      stdout_was = $stdout
      filename = tmp('stdout.log')
      File.open(filename, 'w') do |file|
        $stdout = file
        $>.should == file
        # reset
        $stdout = stdout_was
        $> = file
        $stdout.should == file
        $>.should == file
      end
    ensure
      rm_r filename
      $stdout = stdout_was
    end
  end
end
