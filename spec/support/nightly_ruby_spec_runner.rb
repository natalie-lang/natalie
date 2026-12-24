# This file is used to run the whole ruby/spec suite against Natalie. The results are
# published on natalie-lang.org.
#
# Do not use this script to run specs locally.

require 'concurrent'
require 'yaml'
require 'json'
require 'tempfile'
require_relative '../../test/support/nat_binary'

WAIT_TIMEOUT = 180

index = Integer(ENV.fetch('SHARD_INDEX', '0'))
count = Integer(ENV.fetch('SHARD_COUNT', '1'))
abort 'Invalid shard' unless (0...count).cover?(index)

specs = Dir['spec/**/*_spec.rb'].sort
paths = specs.each_with_index.filter_map { |path, i| path if i % count == index }
puts "Running #{paths.size} specs on shard #{index + 1} of #{count}"

pool = Concurrent::ThreadPoolExecutor.new(
  max_threads: 4,
  max_queue: 0 # unbounded work queue
)
futures = {}
paths.each do |path|
  futures[path] = Concurrent::Future.execute(executor: pool) do
    binary_name = path[..-4]
    current = { compiled: false, timeouted: false, crashed: false, success: 0, failures: 0, errors: 0, error_messages: [] }

    Tempfile.create('natalie-spec-stderr') do |stderr|
      Tempfile.create('natalie-spec-yaml') do |report|
        unless system(NAT_BINARY, '-Itest/support', '-rspec', '--defer-runtime-eval-errors', '-c', binary_name, path, err: stderr)
          current[:error_messages] = [File.read(stderr.path)]
          puts "Spec #{path} could not be compiled"
          next
        end

        current[:compiled] = true

        begin
          pid = Process.spawn("./#{binary_name}", '-f', 'yaml', '-o', report.path, out: File::NULL, err: stderr, pgroup: true)
          deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + WAIT_TIMEOUT
          until (result = Process.wait2(pid, Process::WNOHANG))
            if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline
              puts "Spec #{path} timed out (after #{WAIT_TIMEOUT} seconds)"
              current[:timeouted] = true
              begin
                Process.kill('KILL', -pid)
              rescue Errno::ESRCH
              end
              Process.wait(pid)
              break
            end
            sleep 0.05
          end
          next if current[:timeouted]

          status = result.last
          yaml = YAML.safe_load(File.read(report.path))
          if status.exited? && (status.success? || status.exitstatus == 1) &&
             yaml && yaml["examples"] && yaml["errors"] && yaml["failures"]
            current.merge!(
              success: [yaml["examples"] - yaml["errors"] - yaml["failures"] - yaml.fetch("skipped", 0), 0].max,
              failures: yaml["failures"],
              errors: yaml["errors"],
              error_messages: yaml["exceptions"] || []
            )
            puts "Ran spec #{path}"
          else
            puts "Spec #{path} crashed"
            current[:crashed] = true
            current[:error_messages] = [File.read(stderr.path)]
          end
        ensure
          File.unlink(binary_name)
        end
      end
    end
    current
  end
end
pool.shutdown
pool.wait_for_termination
results = futures.transform_values(&:value!)

File.write("nightly-#{index}.json", JSON.generate(specs: specs, results: results))
