require 'shellwords'

# Run an example in a child when the operation can terminate the process.
def isolated_example(body, timeout: nil)
  source = "describe 'isolated example' do\n  it 'runs' do\n#{body}\n  end\nend\n"
  unless RUBY_ENGINE == 'natalie'
    ruby_exe(source, options: '-Itest/support -rspec', args: '2>&1')
    return
  end

  # A timed example may fork. Give it a session so cleanup reaches its children.
  source = "Process.setsid\n#{source}" if timeout

  executable = tmp('isolated-example')
  output_path = tmp('isolated-example-output')
  ruby_exe(source, options: "-Itest/support -rspec -c #{Shellwords.escape(executable)}", args: '2>&1')
  pid = Process.spawn("exec #{Shellwords.escape(executable)} > #{File::NULL} 2> #{Shellwords.escape(output_path)}")
  if timeout
    deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout
    until (result = Process.wait2(pid, Process::WNOHANG))
      if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline
        begin
          group = Process.getpgid(pid)
          Process.kill(:KILL, group == pid ? -pid : pid)
        rescue Errno::ESRCH
          # The example may have exited since the last wait.
        end
        Process.wait(pid)
        raise SpecFailedException, 'Isolated example timed out'
      end
      sleep 0.01
    end
  else
    result = Process.wait2(pid)
  end
  _, status = result
  return if status.to_i.zero?

  # Read the POSIX wait status because Natalie currently loses the signal in Process::Status#termsig.
  signal = status.to_i & 0x7f
  diagnostic = signal.zero? ? "exit status #{status.exitstatus}" : "signal #{Signal.signame(signal)}"
  raise SpecFailedException, "Isolated example ended with #{diagnostic}\n#{File.read(output_path)}"
ensure
  File.unlink(executable) if executable && File.exist?(executable)
  File.unlink(output_path) if output_path && File.exist?(output_path)
end
