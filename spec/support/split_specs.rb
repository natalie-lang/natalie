require_relative '../../lib/natalie/host_gems'
require 'json'
require 'fileutils'

module TestShards
  # These two files register one Minitest case per selected input file.
  DRIVERS = %w[test/ruby/natalie_test.rb test/ruby/ruby_specs_test.rb].freeze

  def self.files
    Dir.glob(%w[spec/**/*_spec.rb test/natalie/**/*_test.rb test/ruby/*_test.rb]) - DRIVERS
  end

  def self.select(files)
    return files unless ENV['NAT_TEST_SHARD']

    @assignment ||= JSON.parse(File.read(ENV.fetch('NAT_TEST_SHARD')))
    files & @assignment
  end

  def self.split(files, count, times)
    groups = Array.new(count) { [] }
    totals = Array.new(count, 0.0)
    # Place multi-test host files first, then fill the gaps with individual
    # specs. Estimate new files from the median of their own category.
    files.partition { |path| path.start_with?('test/ruby/') }.each do |paths|
      known = times.values_at(*paths).compact.sort
      median = known[known.size / 2] || 1.0
      # Shuffle ties deterministically so a cold start spreads related specs.
      shuffled = paths.sort.shuffle(random: Random.new(42))
      shuffled.sort_by { |path| -times.fetch(path, median) }.each do |path|
        index = totals.each_index.min_by { |i| totals[i] }
        groups[index] << path
        totals[index] += times.fetch(path, median)
      end
    end
    groups
  end

  def self.history(directory, platform)
    times = {}
    Dir.glob("**/#{platform}-group*.json", base: directory).each do |name|
      file = File.join(directory, name)
      data = JSON.parse(File.read(file))
      next unless data.is_a?(Hash)
      data.each { |path, t| times[path] = t if t.is_a?(Numeric) && t.finite? && t.positive? }
    rescue JSON::ParserError
      warn "Ignoring invalid timings in #{file}"
    end
    times
  end
end

if $PROGRAM_NAME == __FILE__
  history, output = ARGV
  FileUtils.mkdir_p(output)
  files = TestShards.files
  { 'linux' => 3, 'macos' => 4 }.each do |platform, count|
    times = TestShards.history(history, platform)
    groups = TestShards.split(files, count, times)
    names = groups.each_with_index.map do |paths, index|
      name = "group#{index + 1}"
      File.write(File.join(output, "#{platform}-#{name}.json"), JSON.generate(paths))
      warn "#{platform} #{name} - #{paths.size} files, #{paths.count { |path| times.key?(path) }} timed"
      name
    end
    puts "#{platform}=#{JSON.generate(names)}"
  end
end
