module Foo
  autoload :UpALevel, "#{__dir__}/up_a_level"

  class Nested
    class A < UpALevel # superclass Foo::UpALevel
    end
  end
end

$foo_nested_loaded = true
