require 'minitest/autorun'
require 'tmpdir'
require_relative '../../spec/support/split_specs'
require_relative '../support/test_timings'

class TestShardsTest < Minitest::Test
  def test_cold_start_covers_every_input_once_per_platform
    files = TestShards.files
    assert_empty files & TestShards::DRIVERS
    assert_includes files, 'test/ruby/compiler_test.rb'
    [3, 4].each do |count|
      groups = TestShards.split(files, count, {})
      assert_equal files.sort, groups.flatten.sort
      assert_equal groups, TestShards.split(files.reverse, count, {})
      sizes = groups.map(&:size)
      assert_operator sizes.max - sizes.min, :<=, 1
    end
  end

  def test_new_specs_fill_gaps_left_by_slow_host_tests
    times = { 'test/ruby/slow_test.rb' => 12, 'a' => 4, 'b' => 4, 'removed' => 200 }
    files = %w[test/ruby/slow_test.rb a b new]
    first, second = TestShards.split(files, 2, times)
    assert_equal ['test/ruby/slow_test.rb'], first
    assert_equal %w[a b new], second.sort
  end

  def test_history_merges_shards_and_ignores_unusable_timings
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, 'linux-group1.json'), '{"a":2,"b":-1,"c":"oops"}')
      File.write(File.join(dir, 'linux-group2.json'), '{"d":3}')
      File.write(File.join(dir, 'macos-group1.json'), '{"a":5}')
      assert_equal({ 'a' => 2, 'd' => 3 }, TestShards.history(dir, 'linux'))
      assert_equal({ 'a' => 5 }, TestShards.history(dir, 'macos'))
    end
  end

  def test_timings_count_generated_cases_individually_and_sum_host_cases
    result = Struct.new(:klass, :source_location, :time)
    spec = 'ruby/spec::spec/language/if_spec.rb'
    nat = 'Natalie tests::test/natalie/pp_test.rb'
    results = [
      result.new(spec, nil, 8.0),
      result.new(nat, nil, 4.0),
      result.new('Host', ['/checkout/test/ruby/host_test.rb', 3], 1.0),
      result.new('Host', ['/checkout/test/ruby/host_test.rb', 8], 2.0),
    ]
    expected = { 'spec/language/if_spec.rb' => 2.0, 'test/natalie/pp_test.rb' => 1.0, 'test/ruby/host_test.rb' => 3.0 }
    assert_equal expected, TestTimings.estimates(results, { spec => :parallel, nat => :parallel }, 4)
  end
end
