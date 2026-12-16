module RbConfig
  SIZEOF = {}
  LIMITS = {}

  rust_call!('nat_rust_rbconfig_populate_sizes', SIZEOF, LIMITS)
end
