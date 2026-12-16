require_relative 'rust_extension/library_loader.rs'
ld_flags! '-ldl'

# Loads a shared library and runs its initializer with `target` as self.
class SharedLibraryLoader
  def self.load(path, symbol, target) = rust_call!('nat_test_load_library', path, symbol, target)
end
