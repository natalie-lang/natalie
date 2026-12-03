autoload :CSAutoloadA, './spec/core/module/fixtures/constants_autoload_a.rb'
autoload :CSAutoloadB, './spec/core/module/fixtures/constants_autoload_b.rb'
autoload :CSAutoloadC, './spec/core/module/fixtures/constants_autoload_c.rb'
module CSAutoloadD
  autoload :InnerModule, './spec/core/module/fixtures/constants_autoload_d.rb'
end
