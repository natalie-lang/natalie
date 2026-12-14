require_relative '../library_loader'

SharedLibraryLoader.load(File.expand_path('../../../build/test/mspec.so', __dir__), 'nat_init_test_mspec', self)
