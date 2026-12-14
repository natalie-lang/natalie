require 'fileutils'
require 'minitest/spec'
require_relative 'support/compare_rubies'
require_relative 'support/sanitizer_instrumentation'

describe 'AddressSanitizer smoke tests' do
  include CompareRubies

  Dir.chdir File.expand_path('..', __dir__)

  before { FileUtils.mkdir_p 'test/tmp' }

  %w[
    examples/hello.rb
    spec/language/block_spec.rb
    spec/language/ensure_spec.rb
    spec/language/rescue_spec.rb
    spec/language/return_spec.rb
    test/natalie/fiber_transfer_test.rb
    test/natalie/libnat_test.rb
    test/natalie/range_test.rb
    test/natalie/yaml_test.rb
  ].each do |path|
    it "runs #{path} without sanitizer diagnostics" do
      # Keep the language and range smoke tests focused on the instrumented runtime.
      disable_gems = path.start_with?('spec/language/') || path == 'test/natalie/range_test.rb'
      compiler_flags = disable_gems ? %w[--disable-gems] : []
      expect(run_nat(path, compiler_flags:)).wont_match(/AddressSanitizer|LeakSanitizer|ASan/)
    end
  end
end
