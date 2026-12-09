# This file is used to run the whole ruby/spec suite against Natalie. The results are
# published on natalie-lang.org.
#
# Do not use this script to run specs locally.

require 'concurrent'
require 'yaml'
require 'json'
require 'tempfile'
require 'uri'
require 'net/http'
require_relative '../../test/support/nat_binary'

WAIT_TIMEOUT = 180

unless ENV['STATS_API_SECRET'].to_s.size > 0
  puts 'No STATS_API_SECRET set, aborting.'
  exit 1
end

pool = Concurrent::ThreadPoolExecutor.new(
  max_threads: 4,
  max_queue: 0 # unbounded work queue
)
success_count = 0
failure_count = 0
error_count = 0
compile_errors = 0
crashed_count = 0
timed_out_count = 0
details = {}

specs = 'spec/**/*_spec.rb'

def recursive_sort(hash)
  hash.keys.sort.reduce({}) do |seed, key|
    seed[key] = hash[key]
    if seed[key].is_a?(Hash)
      seed[key] = recursive_sort(seed[key])
    end
    seed
  end
end

def send_stats(stats)
  uri = URI('https://stats.natalie-lang.org/stats')
  https = Net::HTTP.new(uri.host, uri.port)
  https.use_ssl = true
  form = if stats
           URI.encode_www_form('secret' => ENV['STATS_API_SECRET'], 'stats' => stats.to_json)
         else
           URI.encode_www_form('secret' => ENV['STATS_API_SECRET'])
         end
  https.post(uri.path, form)
end

puts 'Testing stats server before run...'
response = send_stats(nil)
if response.code == '400' && response.body == 'missing "stats" param'
  puts 'Server responded as expected.'
else
  puts 'Server did not respond as expected. I expected to see a 400 error about missing stats.'
  p(status: response.code, body: response.body)
  exit 1
end

puts "Start running specs #{specs}"

Dir[specs].each do |path|
  pool.post {
    binary_name = path[..-4]

    splitted_path = path.split('/')
    current = details
    splitted_path.each do |part|
      current = current[part] ||= {}
    end

    current.merge!(
      compiled: false,
      timeouted: false,
      crashed: false,
      success: 0,
      failures: 0,
      errors: 0,
      error_messages: []
    )

    Tempfile.create('natalie-spec-stderr') do |stderr|
      Tempfile.create('natalie-spec-yaml') do |report|
        unless system(NAT_BINARY, '-Itest/support', '-rspec', '-c', binary_name, path, err: stderr)
          compile_errors += 1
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
              timed_out_count += 1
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
            success_count += current[:success]
            failure_count += current[:failures]
            error_count += current[:errors]
            puts "Ran spec #{path}"
          else
            puts "Spec #{path} crashed"
            current[:crashed] = true
            current[:error_messages] = [File.read(stderr.path)]
            crashed_count += 1
          end
        ensure
          File.unlink(binary_name)
        end
      end
    end
  }
end
pool.shutdown
pool.wait_for_termination

stats = {
  "Successful Examples" => success_count,
  "Failed Examples" => failure_count,
  "Errored Examples" => error_count,
  "Compile Errors" => compile_errors,
  "Crashes" => crashed_count,
  "Timeouts" => timed_out_count,
  "Details" => recursive_sort(details)
}
p stats.reject { |k, _| k == "Details" }

response = send_stats(stats)
if response.code == '201' && response.body.strip == 'ok'
  puts 'Stats accepted by server.'
else
  puts 'Server did not respond as expected. I expected to see a 201 and an "ok" body.'
  p(status: response.code, body: response.body)
  exit 1
end
