require 'natalie/inline'
require 'syslog.rs'

__c_include__ '<syslog.h>'

module Syslog
  VERSION = '0.3.0'.freeze

  module Option
    __constant__('LOG_PID', 'int')
    __constant__('LOG_CONS', 'int')
    __constant__('LOG_ODELAY', 'int')
    __constant__('LOG_NDELAY', 'int')
    __constant__('LOG_NOWAIT', 'int')
    __constant__('LOG_PERROR', 'int')
  end

  module Facility
    __constant__('LOG_AUTH', 'int')
    __constant__('LOG_AUTHPRIV', 'int')
    __constant__('LOG_CONSOLE', 'int')
    __constant__('LOG_CRON', 'int')
    __constant__('LOG_DAEMON', 'int')
    __constant__('LOG_FTP', 'int')
    __constant__('LOG_KERN', 'int')
    __constant__('LOG_LPR', 'int')
    __constant__('LOG_MAIL', 'int')
    __constant__('LOG_NEWS', 'int')
    __constant__('LOG_NTP', 'int')
    __constant__('LOG_SECURITY', 'int')
    __constant__('LOG_SYSLOG', 'int')
    __constant__('LOG_USER', 'int')
    __constant__('LOG_UUCP', 'int')
    __constant__('LOG_LOCAL0', 'int')
    __constant__('LOG_LOCAL1', 'int')
    __constant__('LOG_LOCAL2', 'int')
    __constant__('LOG_LOCAL3', 'int')
    __constant__('LOG_LOCAL4', 'int')
    __constant__('LOG_LOCAL5', 'int')
    __constant__('LOG_LOCAL6', 'int')
    __constant__('LOG_LOCAL7', 'int')
  end

  module Level
    __constant__('LOG_EMERG', 'int')
    __constant__('LOG_ALERT', 'int')
    __constant__('LOG_CRIT', 'int')
    __constant__('LOG_ERR', 'int')
    __constant__('LOG_WARNING', 'int')
    __constant__('LOG_NOTICE', 'int')
    __constant__('LOG_INFO', 'int')
    __constant__('LOG_DEBUG', 'int')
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
