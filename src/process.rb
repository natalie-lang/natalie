require 'natalie/inline'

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
    attr_accessor :exitstatus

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
      !signaled?
    end

    def signaled?
      exitstatus & 128 == 128
    end

    def success?
      return nil if signaled?
      exitstatus == 0
    end

    def termsig
      return nil unless signaled?
      exitstatus & 127
    end
  end

  class << self
    private :__process
  end

  def pid = __process(0)
  def ppid = __process(1)
  def uid = __process(2)
  def euid = __process(3)
  def gid = __process(4)
  def egid = __process(5)

  def uid=(id)
    __process(6, __user_id(id), -1)
    id
  end

  def euid=(id)
    __process(6, -1, __user_id(id))
    id
  end

  def gid=(id)
    __process(7, __group_id(id), -1)
    id
  end

  def egid=(id)
    __process(7, -1, __group_id(id))
    id
  end

  def getpgid(pid) = __process(10, pid)
  def getpgrp = __process(11)
  def setpgrp = __process(12)
  def setsid = __process(13)
  def getpriority(kind, id) = __process(14, kind, id)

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
    __process(15, resource)
  end

  def getsid(pid = nil) = __process(16, pid.nil? ? 0 : pid)
  def clock_gettime(clock) = __process(17, clock)
  def groups = __process(18)

  def kill(signal, *pids)
    raise ArgumentError, "wrong number of arguments (given #{pids.size + 1}, expected 2+)" if pids.empty?
    signal = signal.to_s if signal.is_a?(Symbol)
    number =
      if signal.is_a?(Integer)
        signal
      elsif signal.is_a?(String) || signal.respond_to?(:to_str)
        name = signal.to_str.delete_prefix('SIG')
        Signal.list.fetch(name) { raise ArgumentError, "unsupported signal 'SIG#{name}'" }
      else
        raise ArgumentError, "bad signal type #{signal.class}"
      end
    own_pid = __process(0)
    signal_self = false
    pids.each do |pid|
      pid = __process(25, pid)
      if pid == own_pid && number != 0
        signal_self = true
      else
        __process(19, number, pid)
      end
    end
    raise SignalException, signal if signal_self
    pids.size
  end

  def maxgroups
    @maxgroups ||= __process(20)
  end

  def maxgroups=(count)
    limit = __process(25, count)
    raise ArgumentError, "maxgroups #{limit.inspect} should be positive" unless limit.positive?
    @maxgroups = [limit, __process(20)].min
    count
  end

  def times = Tms.new(*__process(21))
  def wait(pid = -1, flags = nil) = __process(22, pid, flags)

  def fork
    pid = __process(23)
    return pid unless pid.zero?
    return nil unless block_given?
    yield
    __process(24, 0)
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
                  :fork

  class << self
    private

    def __user_id(id)
      return id unless id.is_a?(String)
      __process(8, id) || raise(ArgumentError, "can't find user for #{id}")
    end

    def __group_id(id)
      return id unless id.is_a?(String)
      __process(9, id) || raise(ArgumentError, "can't find group for #{id}")
    end
  end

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
