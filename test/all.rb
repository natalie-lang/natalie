require 'rbconfig'
require_relative '../spec/support/split_specs'

# Natalie expands -r into static requires. Select the shard before compilation
# so unassigned test files don't have to be compiled or loaded.
files = TestShards.select(Dir['test/ruby/*_test.rb']) | TestShards::DRIVERS
requires = files.sort.flat_map { |path| ['-r', File.expand_path(path)] }
ENV['BUNDLE_GEMFILE'] = File.expand_path('Gemfile', __dir__)
ENV.delete('BUNDLE_LOCKFILE')
pid = Process.spawn(RbConfig.ruby, '-r', 'bundler/setup', *requires, 'test/support/test_runner.rb', *ARGV)
exit(Process.wait2(pid).last.exitstatus || 1)
