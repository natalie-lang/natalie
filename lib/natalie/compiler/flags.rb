module Natalie
  class Compiler
    module Flags
      SANITIZE_FLAG = "-fsanitize=#{ENV.fetch('NAT_SANITIZE_FLAG_VALUE', 'address')}".freeze

      LIBNAT_AND_REPL_LINK_FLAGS = %w[-shared -rdynamic -Wl,-undefined,dynamic_lookup].freeze
    end
  end
end
