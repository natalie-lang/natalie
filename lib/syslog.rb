require 'syslog.rs'

c_include! '<syslog.h>'

module Syslog
  VERSION = '0.3.0'.freeze

  module Option
    c_constant!('LOG_PID', 'int')
    c_constant!('LOG_CONS', 'int')
    c_constant!('LOG_ODELAY', 'int')
    c_constant!('LOG_NDELAY', 'int')
    c_constant!('LOG_NOWAIT', 'int')
    c_constant!('LOG_PERROR', 'int')
  end

  module Facility
    c_constant!('LOG_AUTH', 'int')
    c_constant!('LOG_AUTHPRIV', 'int')
    c_constant!('LOG_CONSOLE', 'int')
    c_constant!('LOG_CRON', 'int')
    c_constant!('LOG_DAEMON', 'int')
    c_constant!('LOG_FTP', 'int')
    c_constant!('LOG_KERN', 'int')
    c_constant!('LOG_LPR', 'int')
    c_constant!('LOG_MAIL', 'int')
    c_constant!('LOG_NEWS', 'int')
    c_constant!('LOG_NTP', 'int')
    c_constant!('LOG_SECURITY', 'int')
    c_constant!('LOG_SYSLOG', 'int')
    c_constant!('LOG_USER', 'int')
    c_constant!('LOG_UUCP', 'int')
    c_constant!('LOG_LOCAL0', 'int')
    c_constant!('LOG_LOCAL1', 'int')
    c_constant!('LOG_LOCAL2', 'int')
    c_constant!('LOG_LOCAL3', 'int')
    c_constant!('LOG_LOCAL4', 'int')
    c_constant!('LOG_LOCAL5', 'int')
    c_constant!('LOG_LOCAL6', 'int')
    c_constant!('LOG_LOCAL7', 'int')
  end

  module Level
    c_constant!('LOG_EMERG', 'int')
    c_constant!('LOG_ALERT', 'int')
    c_constant!('LOG_CRIT', 'int')
    c_constant!('LOG_ERR', 'int')
    c_constant!('LOG_WARNING', 'int')
    c_constant!('LOG_NOTICE', 'int')
    c_constant!('LOG_INFO', 'int')
    c_constant!('LOG_DEBUG', 'int')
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
      rust_call!('nat_rust_syslog_open', ident.to_str, options, facility)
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

    def opened? = !rust_call!('nat_rust_syslog_state').nil?
    def ident = rust_call!('nat_rust_syslog_state')&.[](0)
    def options = rust_call!('nat_rust_syslog_state')&.[](1)
    def facility = rust_call!('nat_rust_syslog_state')&.[](2)
    def mask = rust_call!('nat_rust_syslog_state')&.[](3)

    def mask=(mask)
      rust_call!('nat_rust_syslog_set_mask', mask)
    end

    def close
      rust_call!('nat_rust_syslog_close')
    end

    def instance = self

    def inspect
      state = rust_call!('nat_rust_syslog_state')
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
      rust_call!('nat_rust_syslog_write', priority, Kernel.sprintf(format, *args))
      self
    end
  end
end
