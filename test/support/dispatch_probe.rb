require 'natalie/inline'
require_relative 'rust_extension/dispatch_probe.rs'

# Calls a method and returns the `throw` value or exception that escapes it,
# raising if the method returns normally.
class DispatchProbe
  def self.checked_throw(receiver, name, *args, **kwargs, &block)
    __rust_call__('nat_test_checked_send', receiver, name, args, kwargs.empty? ? nil : kwargs, block, false)
  end

  def self.checked_exception(receiver, name, private = false)
    __rust_call__('nat_test_checked_send', receiver, name, [], nil, nil, private)
  end
end
