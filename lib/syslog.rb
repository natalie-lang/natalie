require 'natalie/inline'
require 'syslog.rs'

module Syslog
  VERSION = '0.3.0'.freeze

  # These values match <syslog.h> on macOS and glibc. LOG_CONSOLE, LOG_NTP,
  # and LOG_SECURITY exist only on the BSDs, so they aren't defined here.
  module Option
    LOG_PID = 0x01
    LOG_CONS = 0x02
    LOG_ODELAY = 0x04
    LOG_NDELAY = 0x08
    LOG_NOWAIT = 0x10
    LOG_PERROR = 0x20
  end

  module Facility
    LOG_KERN = 0 << 3
    LOG_USER = 1 << 3
    LOG_MAIL = 2 << 3
    LOG_DAEMON = 3 << 3
    LOG_AUTH = 4 << 3
    LOG_SYSLOG = 5 << 3
    LOG_LPR = 6 << 3
    LOG_NEWS = 7 << 3
    LOG_UUCP = 8 << 3
    LOG_CRON = 9 << 3
    LOG_AUTHPRIV = 10 << 3
    LOG_FTP = 11 << 3
    LOG_LOCAL0 = 16 << 3
    LOG_LOCAL1 = 17 << 3
    LOG_LOCAL2 = 18 << 3
    LOG_LOCAL3 = 19 << 3
    LOG_LOCAL4 = 20 << 3
    LOG_LOCAL5 = 21 << 3
    LOG_LOCAL6 = 22 << 3
    LOG_LOCAL7 = 23 << 3
  end

  module Level
    LOG_EMERG = 0
    LOG_ALERT = 1
    LOG_CRIT = 2
    LOG_ERR = 3
    LOG_WARNING = 4
    LOG_NOTICE = 5
    LOG_INFO = 6
    LOG_DEBUG = 7
  end

  module Macros
    def LOG_MASK(priority) # rubocop:disable Naming/MethodName
      1 << priority.to_int
    end

    def LOG_UPTO(priority) # rubocop:disable Naming/MethodName
      (1 << (priority.to_int + 1)) - 1
    end
  end

  module Constants
    include Option
    include Facility
    include Level
    extend Macros
  end

  include Constants
  extend Macros

  class << self
    def open(ident = nil, options = Syslog::LOG_PID | Syslog::LOG_CONS, facility = Syslog::LOG_USER)
      ident = $0 if ident.nil?
      __rust_call__('nat_rust_syslog_open', ident.to_str, options, facility)
      return self unless block_given?

      finished = false
      begin
        yield self
        finished = true
      ensure
        close if !finished && opened?
      end
      close
      self
    end

    def reopen(...)
      close
      open(...)
    end
    alias open! reopen

    def opened? = !__rust_call__('nat_rust_syslog_state').nil?
    def ident = __rust_call__('nat_rust_syslog_state')&.[](0)
    def options = __rust_call__('nat_rust_syslog_state')&.[](1)
    def facility = __rust_call__('nat_rust_syslog_state')&.[](2)
    def mask = __rust_call__('nat_rust_syslog_state')&.[](3)

    def mask=(mask)
      __rust_call__('nat_rust_syslog_set_mask', mask)
    end

    def close
      __rust_call__('nat_rust_syslog_close')
    end

    def instance = self

    def inspect
      state = __rust_call__('nat_rust_syslog_state')
      return "<##{name}: opened=false>" unless state

      ident, options, facility, mask = state
      "<##{name}: opened=true, ident=\"#{ident}\", options=#{options}, facility=#{facility}, mask=#{mask}>"
    end

    def log(priority, format, *args)
      write(priority, format, *args)
    end

    {
      emerg: Syslog::LOG_EMERG,
      alert: Syslog::LOG_ALERT,
      crit: Syslog::LOG_CRIT,
      err: Syslog::LOG_ERR,
      warning: Syslog::LOG_WARNING,
      notice: Syslog::LOG_NOTICE,
      info: Syslog::LOG_INFO,
      debug: Syslog::LOG_DEBUG,
    }.each { |method, priority| define_method(method) { |format, *args| write(priority, format, *args) } }

    private

    def write(priority, format, *args)
      __rust_call__('nat_rust_syslog_write', priority, Kernel.sprintf(format, *args))
      self
    end
  end
end
