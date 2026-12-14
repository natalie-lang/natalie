require 'json'
require 'minitest/reporters'

class TestTimings < Minitest::Reporters::BaseReporter
  def report
    orders = Minitest::Runnable.runnables.to_h { |suite| [suite.name, suite.test_order] }
    workers = Minitest.parallel_executor&.size || 1
    File.write(ENV.fetch('NAT_TEST_TIMINGS'), JSON.generate(self.class.estimates(tests, orders, workers)))
  end

  def self.estimates(results, orders, workers)
    results.each_with_object(Hash.new(0.0)) do |result, times|
      # The two generated suites use the input path as their nested describe.
      path =
        case result.klass
        when %r{\A(?:ruby/spec|Natalie tests)::(.+)}
          Regexp.last_match(1)
        else
          "test/ruby/#{File.basename(result.source_location.first)}"
        end
      # Serial cases occupy the entire runner. Parallel cases occupy one worker.
      times[path] += orders[result.klass] == :parallel ? result.time / workers : result.time
    end
  end
end
