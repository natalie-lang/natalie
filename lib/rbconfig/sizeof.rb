require 'natalie/inline'

module RbConfig
  SIZEOF = {}
  LIMITS = {}

  __rust_call__('nat_rust_rbconfig_populate_sizes', SIZEOF, LIMITS)
end
