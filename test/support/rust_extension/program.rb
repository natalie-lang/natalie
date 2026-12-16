require_relative 'greeter.rs'
p require_relative('greeter.rs')

p rust_call!('nat_rust_greeter_greet', 'world')
begin
  rust_call!('nat_rust_greeter_fail')
rescue ArgumentError => e
  p e.message
end
