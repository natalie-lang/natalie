$autoload_throw_attempts ||= 0
$autoload_throw_attempts += 1
if $autoload_throw_attempts == 1
  Foo::ThrowFirst = :partial
  throw :autoload_exit, $autoload_throw_value
end
Foo::ThrowFirst = :loaded
