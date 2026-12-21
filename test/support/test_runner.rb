# The bundle is for the runner. Child programs resolve their own dependencies.
ENV.delete('BUNDLE_GEMFILE')

require 'fileutils'
require 'minitest/reporters'
require_relative 'spec_harness'

# Minitest normally discovers plugins with a dynamic require.
ENV['MT_NO_PLUGINS'] = '1'
Minitest.register_plugin('minitest_reporter')

case ENV['REPORTER']
when 'spec'
  Minitest::Reporters.use!(Minitest::Reporters::SpecReporter.new)
when 'progress', nil
  Minitest::Reporters.use!(Minitest::Reporters::ProgressReporter.new(detailed_skip: false))
when 'dots'
  # just use the default reporter
end

if ENV['NAT_TEST_TIMINGS']
  require_relative 'test_timings'
  Minitest::Reporters.use! unless Minitest::Reporters.reporters
  Minitest::Reporters.reporters << TestTimings.new
end

FileUtils.mkdir_p('test/tmp')

SpecHarness.build
