require 'natalie/inline'
require_relative 'greeter.rs'
p require_relative('greeter.rs')

p __rust_call__('nat_rust_greeter_greet', 'world')
begin
  __rust_call__('nat_rust_greeter_fail')
rescue ArgumentError => e
  p e.message
end
