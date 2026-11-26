require 'natalie/inline'

__c_include__ '<unistd.h>'

module Etc
  Passwd = Struct.new(:name, :passwd, :uid, :gid, :gecos, :dir, :shell)
  Group = Struct.new(:name, :passwd, :gid, :mem)

  VERSION = '1.3.0'.freeze

  # confstr(3) and sysconf(3) names
  __constant__('CS_PATH', 'int', '_CS_PATH')
  __constant__('SC_ARG_MAX', 'int', '_SC_ARG_MAX')
  __constant__('SC_CHILD_MAX', 'int', '_SC_CHILD_MAX')
  __constant__('SC_HOST_NAME_MAX', 'int', '_SC_HOST_NAME_MAX')
  __constant__('SC_LOGIN_NAME_MAX', 'int', '_SC_LOGIN_NAME_MAX')
  __constant__('SC_NGROUPS_MAX', 'int', '_SC_NGROUPS_MAX')
  __constant__('SC_CLK_TCK', 'int', '_SC_CLK_TCK')
  __constant__('SC_OPEN_MAX', 'int', '_SC_OPEN_MAX')
  __constant__('SC_PAGESIZE', 'int', '_SC_PAGESIZE')
  __constant__('SC_PAGE_SIZE', 'int', '_SC_PAGE_SIZE')
  __constant__('SC_RE_DUP_MAX', 'int', '_SC_RE_DUP_MAX')
  __constant__('SC_STREAM_MAX', 'int', '_SC_STREAM_MAX')
  __constant__('SC_SYMLOOP_MAX', 'int', '_SC_SYMLOOP_MAX')
  __constant__('SC_TTY_NAME_MAX', 'int', '_SC_TTY_NAME_MAX')
  __constant__('SC_TZNAME_MAX', 'int', '_SC_TZNAME_MAX')
  __constant__('SC_VERSION', 'int', '_SC_VERSION')

  def self.confstr(name) = __rust_call__('nat_rust_etc_confstr', name)
  def self.endgrent = __rust_call__('nat_rust_etc_endgrent')
  def self.endpwent = __rust_call__('nat_rust_etc_endpwent')
  def self.getgrent = __rust_call__('nat_rust_etc_getgrent')
  def self.getgrgid(gid = nil) = __rust_call__('nat_rust_etc_getgrgid', gid)
  def self.getgrnam(name) = __rust_call__('nat_rust_etc_getgrnam', name)
  def self.getlogin = __rust_call__('nat_rust_etc_getlogin')
  def self.getpwent = __rust_call__('nat_rust_etc_getpwent')
  def self.getpwnam(name) = __rust_call__('nat_rust_etc_getpwnam', name)
  def self.getpwuid(uid = nil) = __rust_call__('nat_rust_etc_getpwuid', uid)
  def self.nprocessors = __rust_call__('nat_rust_etc_nprocessors')
  def self.setgrent = __rust_call__('nat_rust_etc_setgrent')
  def self.setpwent = __rust_call__('nat_rust_etc_setpwent')
  def self.sysconf(name) = __rust_call__('nat_rust_etc_sysconf', name)
  def self.systmpdir = __rust_call__('nat_rust_etc_systmpdir')
  def self.uname = __rust_call__('nat_rust_etc_uname')
end
