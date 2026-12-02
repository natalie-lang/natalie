require 'natalie/inline'
require_relative 'rust_extension/library_loader.rs'
__ld_flags__ '-ldl'

# Loads a shared library and runs its initializer with `target` as self.
class SharedLibraryLoader
  def self.load(path, symbol, target) = __rust_call__('nat_test_load_library', path, symbol, target)
end
