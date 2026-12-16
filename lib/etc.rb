c_include! '<unistd.h>'

module Etc
  Passwd = Struct.new(:name, :passwd, :uid, :gid, :gecos, :dir, :shell)
  Group = Struct.new(:name, :passwd, :gid, :mem)

  VERSION = '1.3.0'.freeze

  # confstr(3) and sysconf(3) names
  c_constant!('CS_PATH', 'int', '_CS_PATH')
  c_constant!('SC_ARG_MAX', 'int', '_SC_ARG_MAX')
  c_constant!('SC_CHILD_MAX', 'int', '_SC_CHILD_MAX')
  c_constant!('SC_HOST_NAME_MAX', 'int', '_SC_HOST_NAME_MAX')
  c_constant!('SC_LOGIN_NAME_MAX', 'int', '_SC_LOGIN_NAME_MAX')
  c_constant!('SC_NGROUPS_MAX', 'int', '_SC_NGROUPS_MAX')
  c_constant!('SC_CLK_TCK', 'int', '_SC_CLK_TCK')
  c_constant!('SC_OPEN_MAX', 'int', '_SC_OPEN_MAX')
  c_constant!('SC_PAGESIZE', 'int', '_SC_PAGESIZE')
  c_constant!('SC_PAGE_SIZE', 'int', '_SC_PAGE_SIZE')
  c_constant!('SC_RE_DUP_MAX', 'int', '_SC_RE_DUP_MAX')
  c_constant!('SC_STREAM_MAX', 'int', '_SC_STREAM_MAX')
  c_constant!('SC_SYMLOOP_MAX', 'int', '_SC_SYMLOOP_MAX')
  c_constant!('SC_TTY_NAME_MAX', 'int', '_SC_TTY_NAME_MAX')
  c_constant!('SC_TZNAME_MAX', 'int', '_SC_TZNAME_MAX')
  c_constant!('SC_VERSION', 'int', '_SC_VERSION')

  def self.confstr(name) = rust_call!('nat_rust_etc_confstr', name)
  def self.endgrent = rust_call!('nat_rust_etc_endgrent')
  def self.endpwent = rust_call!('nat_rust_etc_endpwent')
  def self.getgrent = rust_call!('nat_rust_etc_getgrent')
  def self.getgrgid(gid = nil) = rust_call!('nat_rust_etc_getgrgid', gid)
  def self.getgrnam(name) = rust_call!('nat_rust_etc_getgrnam', name)
  def self.getlogin = rust_call!('nat_rust_etc_getlogin')
  def self.getpwent = rust_call!('nat_rust_etc_getpwent')
  def self.getpwnam(name) = rust_call!('nat_rust_etc_getpwnam', name)
  def self.getpwuid(uid = nil) = rust_call!('nat_rust_etc_getpwuid', uid)
  def self.nprocessors = rust_call!('nat_rust_etc_nprocessors')
  def self.setgrent = rust_call!('nat_rust_etc_setgrent')
  def self.setpwent = rust_call!('nat_rust_etc_setpwent')
  def self.sysconf(name) = rust_call!('nat_rust_etc_sysconf', name)
  def self.systmpdir = rust_call!('nat_rust_etc_systmpdir')
  def self.uname = rust_call!('nat_rust_etc_uname')
end
