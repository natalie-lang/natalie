require 'fileutils'
require 'minitest/reporters'
require_relative 'support/spec_harness'

case ENV['REPORTER']
when 'spec'
  Minitest::Reporters.use!(Minitest::Reporters::SpecReporter.new)
when 'progress', nil
  Minitest::Reporters.use!(Minitest::Reporters::ProgressReporter.new(detailed_skip: false))
when 'dots'
  # just use the default reporter
end

FileUtils.mkdir_p(File.expand_path('tmp', __dir__))

SpecHarness.build
Dir[File.expand_path('ruby/*_test.rb', __dir__)].each { |path| load(path) }
