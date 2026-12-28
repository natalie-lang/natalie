c_include! '<sys/resource.h>'
c_include! '<sys/wait.h>'
c_include! '<time.h>'

module Process
  c_constant!('CLOCK_BOOTTIME', 'int')
  c_constant!('CLOCK_BOOTTIME_ALARM', 'int')
  c_constant!('CLOCK_MONOTONIC', 'int')
  c_constant!('CLOCK_MONOTONIC_COARSE', 'int')
  c_constant!('CLOCK_MONOTONIC_FAST', 'int')
  c_constant!('CLOCK_MONOTONIC_PRECISE', 'int')
  c_constant!('CLOCK_MONOTONIC_RAW', 'int')
  c_constant!('CLOCK_MONOTONIC_RAW_APPROX', 'int')
  c_constant!('CLOCK_PROCESS_CPUTIME_ID', 'int')
  c_constant!('CLOCK_PROF', 'int')
  c_constant!('CLOCK_REALTIME', 'int')
  c_constant!('CLOCK_REALTIME_ALARM', 'int')
  c_constant!('CLOCK_REALTIME_COARSE', 'int')
  c_constant!('CLOCK_REALTIME_FAST', 'int')
  c_constant!('CLOCK_REALTIME_PRECISE', 'int')
  c_constant!('CLOCK_SECOND', 'int')
  c_constant!('CLOCK_TAI', 'int')
  c_constant!('CLOCK_THREAD_CPUTIME_ID', 'int')
  c_constant!('CLOCK_UPTIME', 'int')
  c_constant!('CLOCK_UPTIME_FAST', 'int')
  c_constant!('CLOCK_UPTIME_PRECISE', 'int')
  c_constant!('CLOCK_UPTIME_RAW', 'int')
  c_constant!('CLOCK_UPTIME_RAW_APPROX', 'int')
  c_constant!('CLOCK_VIRTUAL', 'int')
  c_constant!('CLOCK_VIRTUAL', 'int')
  c_constant!('PRIO_PGRP', 'int')
  c_constant!('PRIO_PROCESS', 'int')
  c_constant!('PRIO_USER', 'int')
  c_constant!('RLIMIT_AS', 'int')
  c_constant!('RLIMIT_CORE', 'int')
  c_constant!('RLIMIT_CPU', 'int')
  c_constant!('RLIMIT_DATA', 'int')
  c_constant!('RLIMIT_FSIZE', 'int')
  c_constant!('RLIMIT_MEMLOCK', 'int')
  c_constant!('RLIMIT_MSGQUEUE', 'int')
  c_constant!('RLIMIT_NICE', 'int')
  c_constant!('RLIMIT_NOFILE', 'int')
  c_constant!('RLIMIT_NPROC', 'int')
  c_constant!('RLIMIT_NPTS', 'int')
  c_constant!('RLIMIT_RSS', 'int')
  c_constant!('RLIMIT_RTPRIO', 'int')
  c_constant!('RLIMIT_RTTIME', 'int')
  c_constant!('RLIMIT_SBSIZE', 'int')
  c_constant!('RLIMIT_SIGPENDING', 'int')
  c_constant!('RLIMIT_STACK', 'int')
  c_constant!('RLIM_INFINITY', 'bigint')
  c_constant!('RLIM_SAVED_CUR', 'bigint')
  c_constant!('RLIM_SAVED_MAX', 'bigint')
  c_constant!('WNOHANG', 'int')
  c_constant!('WUNTRACED', 'int')

  class Status
    attr_accessor :pid
    attr_accessor :to_i
    def exitstatus
      (@to_i >> 8) & 0xff if exited?
    end

    def inspect
      "#<Process::Status: pid #{pid} exit #{exitstatus}>"
    end

    def ==(other)
      if other.is_a?(self.class)
        pid == other.pid && to_i == other.to_i && exitstatus == other.exitstatus
      else
        other.is_a?(Integer) && to_i == other
      end
    end

    def exited?
      @to_i & 127 == 0
    end

    def signaled?
      signal = @to_i & 127
      signal != 0 && signal != 127
    end

    def success?
      return nil unless exited?
      exitstatus == 0
    end

    def termsig
      return nil unless signaled?
      @to_i & 127
    end
  end

  class Waiter < Thread
    class << self
      alias start_waiting new
      private :start_waiting
      undef_method :new
    end

    def pid = self[:pid]
  end

  def argv0 = rust_call!('nat_rust_process_argv0')
  def pid = rust_call!('nat_rust_process_pid')
  def self.last_status = $?
  def ppid = rust_call!('nat_rust_process_parent_pid')
  def uid = rust_call!('nat_rust_process_uid')
  def euid = rust_call!('nat_rust_process_euid')
  def gid = rust_call!('nat_rust_process_gid')
  def egid = rust_call!('nat_rust_process_egid')

  def uid=(id)
    rust_call!('nat_rust_process_set_user_ids', id, -1)
    id
  end

  def euid=(id)
    rust_call!('nat_rust_process_set_user_ids', -1, id)
    id
  end

  def gid=(id)
    rust_call!('nat_rust_process_set_group_ids', id, -1)
    id
  end

  def egid=(id)
    rust_call!('nat_rust_process_set_group_ids', -1, id)
    id
  end

  def getpgid(pid) = rust_call!('nat_rust_process_getpgid', pid)
  def getpgrp = rust_call!('nat_rust_process_getpgrp')
  def setpgrp = rust_call!('nat_rust_process_setpgrp')
  def setproctitle(title) = rust_call!('nat_rust_process_setproctitle', title)
  def setsid = rust_call!('nat_rust_process_setsid')
  def getpriority(kind, id) = rust_call!('nat_rust_process_getpriority', kind, id)

  def getrlimit(resource)
    name =
      case resource
      when Symbol
        resource
      when String
        resource.to_sym
      else
        if resource.respond_to?(:to_str)
          converted = resource.to_str
          converted.to_sym if converted.is_a?(String)
        end
      end
    if name
      constant = :"RLIMIT_#{name}"
      resource = Process.const_get(constant) if Process.constants.include?(constant)
      raise ArgumentError, "invalid resource name: #{name}" unless resource.is_a?(Integer)
    end
    rust_call!('nat_rust_process_getrlimit', resource)
  end

  def getsid(pid = nil) = rust_call!('nat_rust_process_getsid', pid.nil? ? 0 : pid)
  def clock_gettime(clock, unit = nil) = rust_call!('nat_rust_process_clock_gettime', clock, unit)
  def groups = rust_call!('nat_rust_process_groups')

  def kill(signal, *pids)
    raise ArgumentError, "wrong number of arguments (given #{pids.size + 1}, expected 2+)" if pids.empty?
    signal = signal.to_s if signal.is_a?(Symbol)
    number =
      if signal.is_a?(Integer)
        signal
      elsif signal.is_a?(String) || signal.respond_to?(:to_str)
        name = signal.to_str
        group = name.start_with?('-')
        name = name.delete_prefix('-').delete_prefix('SIG')
        value = Signal.list.fetch(name) { raise ArgumentError, "unsupported signal 'SIG#{name}'" }
        group ? -value : value
      else
        raise ArgumentError, "bad signal type #{signal.class}"
      end
    own_pid = rust_call!('nat_rust_process_pid')
    signal_self = false
    pids.each do |pid|
      pid = rust_call!('nat_rust_process_to_integer', pid)
      if pid == own_pid && number.positive? && !rust_call!('nat_rust_signal_has_disposition', number)
        signal_self = true
      else
        rust_call!('nat_rust_process_kill', number, pid)
      end
    end
    if signal_self
      exception = number == Signal.list['INT'] ? Interrupt : SignalException
      Thread.main.raise(exception.new(number))
    end
    pids.size
  end

  def maxgroups = rust_call!('nat_rust_process_max_groups')
  def maxgroups=(count)
    rust_call!('nat_rust_process_set_max_groups', count)
  end

  def times = Tms.new(*rust_call!('nat_rust_process_times'))
  def wait(pid = -1, flags = nil) = rust_call!('nat_rust_process_wait', pid, flags)

  def detach(pid)
    pid = rust_call!('nat_rust_process_to_pid', pid)
    ready = Queue.new
    waiter =
      Waiter.__send__(:start_waiting) do
        begin
          Thread.current[:pid] = pid
        ensure
          ready << true
        end

        rust_call!('nat_rust_process_wait_detached', pid)
      end
    ready.pop
    waiter
  end

  def self._fork = rust_call!('nat_rust_process_fork')

  def fork
    pid = Process._fork
    return pid unless pid.zero?
    return nil unless block_given?
    yield
    rust_call!('nat_rust_process_exit', 0)
  end

  module_function :argv0,
                  :pid,
                  :ppid,
                  :uid,
                  :euid,
                  :gid,
                  :egid,
                  :uid=,
                  :euid=,
                  :gid=,
                  :egid=,
                  :getpgid,
                  :getpgrp,
                  :setpgrp,
                  :setproctitle,
                  :setsid,
                  :getpriority,
                  :getrlimit,
                  :getsid,
                  :clock_gettime,
                  :groups,
                  :kill,
                  :maxgroups,
                  :maxgroups=,
                  :times,
                  :wait,
                  :detach,
                  :fork

  module UID
    def self.eid = Process.euid
    def self.rid = Process.uid
  end

  module GID
    def self.eid = Process.egid
    def self.rid = Process.gid
  end

  module Sys
    def self.getegid = Process.egid
    def self.geteuid = Process.euid
    def self.getgid = Process.gid
    def self.getuid = Process.uid
  end

  # According to the docs, Process.waitpid is an alias for Process.pid, but it looks like the
  # return values are different.
  # This version passes the specs, if any inconsistency with MRI is found, those specs should
  # be expanded.
  def waitpid(...)
    wait(...)
    nil
  end

  module_function :waitpid

  def wait2(...)
    result = wait(...)
    return nil if result == 0
    [result, $?]
  end
  module_function :wait2
  alias waitpid2 wait2
  class << self
    alias waitpid2 wait2
  end

  def warmup = true
  module_function :warmup
end
