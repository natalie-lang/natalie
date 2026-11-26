require 'natalie/inline'

module Etc
  Passwd = Struct.new(:name, :passwd, :uid, :gid, :gecos, :dir, :shell)
  Group = Struct.new(:name, :passwd, :gid, :mem)

  VERSION = '1.3.0'.freeze

  # confstr(3) and sysconf(3) names
  __rust_call__('nat_rust_define_etc_constants')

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
