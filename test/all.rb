require 'fileutils'
require 'minitest/reporters'
require_relative 'support/spec_harness'
require_relative '../spec/support/split_specs'

case ENV['REPORTER']
when 'spec'
  Minitest::Reporters.use!(Minitest::Reporters::SpecReporter.new)
when 'progress', nil
  Minitest::Reporters.use!(Minitest::Reporters::ProgressReporter.new(detailed_skip: false))
when 'dots'
  # just use the default reporter
end

if ENV['NAT_TEST_TIMINGS']
  require_relative 'support/test_timings'
  Minitest::Reporters.use! unless Minitest::Reporters.reporters
  Minitest::Reporters.reporters << TestTimings.new
end

FileUtils.mkdir_p(File.expand_path('tmp', __dir__))

SpecHarness.build
root = File.expand_path('..', __dir__)
files = Dir['test/ruby/*_test.rb', base: root]
(TestShards.select(files) | TestShards::DRIVERS).sort.each { |path| load File.join(root, path) }
