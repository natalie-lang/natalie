require 'minitest/spec'
require 'minitest/autorun'
require 'shellwords'
require 'time'
require_relative '../../spec/support/split_specs'
require_relative '../support/nat_binary'
require_relative '../support/spec_harness'
require_relative '../support/command'

describe 'ruby/spec' do
  parallelize_me!

  def spec_timeout(path)
    return ENV['SPEC_TIMEOUT'].to_i if ENV['SPEC_TIMEOUT']

    case path
    when %r{core/(thread|conditionvariable)}
      480
    when 'spec/language/regexp/escapes_spec.rb'
      # The delimiter examples compile 54 eval strings in separate processes.
      480
    when 'spec/core/kernel/warn_spec.rb'
      # The RubyGems warning example compiles a second Natalie program.
      240
    else
      120
    end
  end

  Dir.chdir File.expand_path('../..', __dir__)
  files =
    if ENV['DEBUG_COMPILER']
      # I use this when I'm working on the compiler,
      # as it catches 99% of bugs and finishes a lot quicker.
      Dir['spec/language/*_spec.rb']
    else
      Dir['spec/**/*_spec.rb']
    end

  files = TestShards.select(files)
  if !(glob = ENV['GLOB']).to_s.empty?
    # GLOB="spec/core/io/*_spec.rb,spec/core/thread/*_spec.rb" rake test
    glob_files = files & Dir.glob(glob.split(','))
    puts "Matched #{glob_files.size} out of #{files.size} total spec files:"
    puts glob_files.to_a
    files = glob_files
  end

  build_dir = File.expand_path('test/build')
  build_flags = ["--build-dir=#{build_dir}", '--build-quietly']
  # MSpec passes these flags both through the shell and as individual arguments.
  ruby_flags = ["--build-dir=#{build_dir.shellescape}", '--build-quietly', ENV['RUBY_FLAGS']].compact.join(' ')

  files.each do |path|
    describe path do
      it 'passes all specs' do
        timeout = spec_timeout(path)
        # The Digest probe uses only a default gem. Frozen literals require
        # a source build of the RubyGems prelude, which the probe does not need.
        child_flags = path == 'spec/library/digest/sha256/file_spec.rb' ? "#{ruby_flags} --disable-gems" : ruby_flags
        out =
          Command.new(
            NAT_BINARY,
            *build_flags,
            '-I',
            'test/support',
            *SpecHarness.flags,
            '-r',
            'spec',
            path,
            timeout:,
            env: {
              'RUBY_FLAGS' => child_flags,
            },
          ).run
        puts out if ENV['DEBUG']
        expect(out).must_match(/\d+ examples?, \d+ expectations?, 0 failures, 0 errors, \d+ tagged/)
      end
    end
  end
end
