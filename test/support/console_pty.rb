# The host Ruby provides PTY for the interactive terminal probe.
require 'pty'
require 'timeout'

program, inputrc = ARGV
output = +''.b
status = nil
env = { 'TERM' => 'xterm-256color', 'INPUTRC' => inputrc }
PTY.spawn(env, program) do |reader, writer, pid|
  cursor_responses = 0
  sent_line = false
  begin
    Timeout.timeout(30) do
      loop do
        output << reader.readpartial(4096)
        requests = output.scan("\e[6n").length
        while cursor_responses < requests
          writer.write("\e[1;1R")
          cursor_responses += 1
        end
        if !sent_line && output.include?('prompt> ')
          writer.write("hellx\x7fo\r")
          sent_line = true
        end
      end
    end
  rescue EOFError, Errno::EIO
    _, status = Process.wait2(pid)
  rescue PTY::ChildExited => error
    status = error.status
  ensure
    unless status
      begin
        Process.kill('KILL', pid)
        Process.wait(pid)
      rescue Errno::ESRCH, Errno::ECHILD
      end
    end
  end
end
print output
exit(status.exitstatus || 1)
