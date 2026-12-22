#!/usr/bin/env ruby

require_relative '../lib/natalie/host_gems'
require 'etc'
require 'fileutils'
require 'json'
require 'optparse'
require 'rbconfig'
require 'shellwords'
require 'tmpdir'

# Run unchanged specs, including ruby_exe children, with bounded deadlines.
class LlvmSpecRunner
  ROOT = File.expand_path('..', __dir__)
  CLI = File.join(ROOT, 'exe/natalie')

  def initialize(argv)
    @jobs = [Etc.nprocessors, 4].min
    @timeout = 120
    @load_paths = []
    @report = File.join(ROOT, 'build/llvm-spec-results.json')
    parser =
      OptionParser.new do |opts|
        opts.banner = 'Usage: ruby tools/llvm_spec_runner.rb [options] SPEC_OR_GLOB ...'
        opts.on('-IPATH', 'Add a load path for the spec harness') { |path| @load_paths << "-I#{path}" }
        opts.on('--jobs=N', Integer) { |n| @jobs = n }
        opts.on('--timeout=SECONDS', Float) { |n| @timeout = n }
        opts.on('--report=PATH') { |path| @report = File.expand_path(path) }
        opts.on('--build-dir=PATH') { |path| @build_dir = File.expand_path(path) }
        opts.on('-h', '--help') do
          puts opts
          exit
        end
      end
    parser.parse!(argv)
    raise ArgumentError, 'jobs and timeout must be positive' unless @jobs.positive? && @timeout.positive?
    @files =
      Dir.chdir(ROOT) { argv.flat_map { |pattern| Dir.glob(pattern) }.select { |path| File.file?(path) }.uniq.sort }
    raise ArgumentError, parser.to_s if @files.empty?
  end

  def driver(path)
    command = [RbConfig.ruby, CLI, *compiler_options].shelljoin
    File.write(path, "#!/bin/sh\nexec #{command} \"$@\"\n")
    File.chmod(0o755, path)
  end

  def compiler_options
    return [] unless @build_dir

    ["--build-dir=#{File.join(@build_dir, 'llvm')}", '--build-quietly']
  end

  def run_spec(file, driver_path, directory, index)
    stdout_path = File.join(directory, "#{index}.out")
    stderr_path = File.join(directory, "#{index}.err")
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    pid =
      Process.spawn(
        { 'NAT_BINARY' => driver_path, 'RUBY_EXE' => driver_path, 'NATALIE_SPEC_STATS' => '1' },
        RbConfig.ruby,
        CLI,
        *compiler_options,
        '-Itest/support',
        *@load_paths,
        '-rspec',
        file,
        chdir: ROOT,
        out: stdout_path,
        err: stderr_path,
        pgroup: true,
      )
    timed_out = false
    until (wait = Process.wait2(pid, Process::WNOHANG))
      if Process.clock_gettime(Process::CLOCK_MONOTONIC) - started > @timeout
        timed_out = true
        begin
          Process.kill('KILL', -pid)
        rescue Errno::ESRCH
        end
        wait = Process.wait2(pid)
        break
      end
      sleep 0.05
    end
    status = wait.last
    stdout = File.binread(stdout_path).force_encoding(Encoding::UTF_8).scrub
    stderr = File.binread(stderr_path).force_encoding(Encoding::UTF_8).scrub
    counts = %w[passed failed errored skipped].to_h { |name| [name, 0] }
    if (summary = stdout.lines.reverse.find { |line| line.start_with?('Natalie spec counts: ') })
      summary.scan(/(\d+) (passed|failed|errored|skipped)/) { |count, name| counts[name] = count.to_i }
    end
    {
      success: status.success? && !timed_out,
      exit_status: status.exitstatus,
      signal: status.termsig,
      timed_out: timed_out,
      seconds: (Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).round(3),
      counts: counts,
      stdout: stdout,
      stderr: stderr,
    }
  end

  def classify(result)
    return 'failed' unless result[:success]
    result[:counts]['passed'].zero? ? 'empty' : 'passed'
  end

  def run
    results = []
    lock = Mutex.new
    queue = Queue.new
    @files.each_with_index { |file, index| queue << [file, index] }
    Dir.mktmpdir('natalie-spec-drivers') do |directory|
      driver_path = File.join(directory, 'llvm')
      driver(driver_path)
      workers =
        [@jobs, @files.size].min.times.map do
          Thread.new do
            loop do
              begin
                file, index = queue.pop(true)
              rescue ThreadError
                break
              end
              result = run_spec(file, driver_path, directory, index)
              outcome = { file: file, outcome: classify(result), runs: { 'llvm' => result } }
              lock.synchronize do
                results << outcome
                warn "#{results.size}/#{@files.size} #{outcome[:outcome]} #{file}"
              end
            end
          end
        end
      workers.each(&:value)
    end
    summary = results.group_by { |r| r[:outcome] }.transform_values(&:size)
    examples = results.select { |r| r[:outcome] == 'passed' }.sum { |r| r[:runs].fetch('llvm')[:counts]['passed'] }
    FileUtils.mkdir_p(File.dirname(@report))
    File.write(
      @report,
      JSON.pretty_generate(
        {
          backends: %w[llvm],
          jobs: @jobs,
          timeout: @timeout,
          summary: summary,
          passed_examples: examples,
          results: results.sort_by { |r| r[:file] },
        },
      ) + "\n",
    )
    puts "#{summary.inspect}; #{examples} passed examples in successful files"
    puts "Report: #{@report}"
    summary.keys.all? { |key| %w[passed empty].include?(key) }
  end
end

if $PROGRAM_NAME == __FILE__
  begin
    exit(LlvmSpecRunner.new(ARGV).run ? 0 : 1)
  rescue ArgumentError, OptionParser::ParseError => error
    warn error.message
    exit 2
  end
end
