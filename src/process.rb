require 'natalie/inline'

__c_include__ '<sys/resource.h>'
__c_include__ '<sys/wait.h>'
__c_include__ '<time.h>'

module Process
  __constant__('CLOCK_BOOTTIME', 'int')
  __constant__('CLOCK_BOOTTIME_ALARM', 'int')
  __constant__('CLOCK_MONOTONIC', 'int')
  __constant__('CLOCK_MONOTONIC_COARSE', 'int')
  __constant__('CLOCK_MONOTONIC_FAST', 'int')
  __constant__('CLOCK_MONOTONIC_PRECISE', 'int')
  __constant__('CLOCK_MONOTONIC_RAW', 'int')
  __constant__('CLOCK_MONOTONIC_RAW_APPROX', 'int')
  __constant__('CLOCK_PROCESS_CPUTIME_ID', 'int')
  __constant__('CLOCK_PROF', 'int')
  __constant__('CLOCK_REALTIME', 'int')
  __constant__('CLOCK_REALTIME_ALARM', 'int')
  __constant__('CLOCK_REALTIME_COARSE', 'int')
  __constant__('CLOCK_REALTIME_FAST', 'int')
  __constant__('CLOCK_REALTIME_PRECISE', 'int')
  __constant__('CLOCK_SECOND', 'int')
  __constant__('CLOCK_TAI', 'int')
  __constant__('CLOCK_THREAD_CPUTIME_ID', 'int')
  __constant__('CLOCK_UPTIME', 'int')
  __constant__('CLOCK_UPTIME_FAST', 'int')
  __constant__('CLOCK_UPTIME_PRECISE', 'int')
  __constant__('CLOCK_UPTIME_RAW', 'int')
  __constant__('CLOCK_UPTIME_RAW_APPROX', 'int')
  __constant__('CLOCK_VIRTUAL', 'int')
  __constant__('CLOCK_VIRTUAL', 'int')
  __constant__('PRIO_PGRP', 'int')
  __constant__('PRIO_PROCESS', 'int')
  __constant__('PRIO_USER', 'int')
  __constant__('RLIMIT_AS', 'int')
  __constant__('RLIMIT_CORE', 'int')
  __constant__('RLIMIT_CPU', 'int')
  __constant__('RLIMIT_DATA', 'int')
  __constant__('RLIMIT_FSIZE', 'int')
  __constant__('RLIMIT_MEMLOCK', 'int')
  __constant__('RLIMIT_MSGQUEUE', 'int')
  __constant__('RLIMIT_NICE', 'int')
  __constant__('RLIMIT_NOFILE', 'int')
  __constant__('RLIMIT_NPROC', 'int')
  __constant__('RLIMIT_NPTS', 'int')
  __constant__('RLIMIT_RSS', 'int')
  __constant__('RLIMIT_RTPRIO', 'int')
  __constant__('RLIMIT_RTTIME', 'int')
  __constant__('RLIMIT_SBSIZE', 'int')
  __constant__('RLIMIT_SIGPENDING', 'int')
  __constant__('RLIMIT_STACK', 'int')
  __constant__('RLIM_INFINITY', 'bigint')
  __constant__('RLIM_SAVED_CUR', 'bigint')
  __constant__('RLIM_SAVED_MAX', 'bigint')
  __constant__('WNOHANG', 'int')
  __constant__('WUNTRACED', 'int')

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

  def pid = __rust_call__('nat_rust_process_pid')
  def self.last_status = $?
  def ppid = __rust_call__('nat_rust_process_parent_pid')
  def uid = __rust_call__('nat_rust_process_uid')
  def euid = __rust_call__('nat_rust_process_euid')
  def gid = __rust_call__('nat_rust_process_gid')
  def egid = __rust_call__('nat_rust_process_egid')

  def uid=(id)
    __rust_call__('nat_rust_process_set_user_ids', id, -1)
    id
  end

  def euid=(id)
    __rust_call__('nat_rust_process_set_user_ids', -1, id)
    id
  end

  def gid=(id)
    __rust_call__('nat_rust_process_set_group_ids', id, -1)
    id
  end

  def egid=(id)
    __rust_call__('nat_rust_process_set_group_ids', -1, id)
    id
  end

  def getpgid(pid) = __rust_call__('nat_rust_process_getpgid', pid)
  def getpgrp = __rust_call__('nat_rust_process_getpgrp')
  def setpgrp = __rust_call__('nat_rust_process_setpgrp')
  def setsid = __rust_call__('nat_rust_process_setsid')
  def getpriority(kind, id) = __rust_call__('nat_rust_process_getpriority', kind, id)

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
    __rust_call__('nat_rust_process_getrlimit', resource)
  end

  def getsid(pid = nil) = __rust_call__('nat_rust_process_getsid', pid.nil? ? 0 : pid)
  def clock_gettime(clock) = __rust_call__('nat_rust_process_clock_gettime', clock)
  def groups = __rust_call__('nat_rust_process_groups')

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
    own_pid = __rust_call__('nat_rust_process_pid')
    signal_self = false
    pids.each do |pid|
      pid = __rust_call__('nat_rust_process_to_integer', pid)
      if pid == own_pid && number.positive? && !__rust_call__('nat_rust_signal_has_disposition', number)
        signal_self = true
      else
        __rust_call__('nat_rust_process_kill', number, pid)
      end
    end
    raise SignalException, signal if signal_self
    pids.size
  end

  def maxgroups = __rust_call__('nat_rust_process_max_groups')
  def maxgroups=(count)
    __rust_call__('nat_rust_process_set_max_groups', count)
  end

  def times = Tms.new(*__rust_call__('nat_rust_process_times'))
  def wait(pid = -1, flags = nil) = __rust_call__('nat_rust_process_wait', pid, flags)

  def detach(pid)
    pid = __rust_call__('nat_rust_process_to_pid', pid)
    ready = Queue.new
    waiter =
      Waiter.__send__(:start_waiting) do
        begin
          Thread.current[:pid] = pid
        ensure
          ready << true
        end

        __rust_call__('nat_rust_process_wait_detached', pid)
      end
    ready.pop
    waiter
  end

  def fork
    pid = __rust_call__('nat_rust_process_fork')
    return pid unless pid.zero?
    return nil unless block_given?
    yield
    __rust_call__('nat_rust_process_exit', 0)
  end

  module_function :pid,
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

  def warmup = true
  module_function :warmup
end
