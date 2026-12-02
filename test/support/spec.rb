require_relative 'nat_binary'
require 'rbconfig'
require 'tempfile'

$LOAD_PATH.unshift File.expand_path('../../ext/mspec/lib', __dir__)
ENV['RUBY_EXE'] ||= RUBY_ENGINE == 'natalie' ? NAT_BINARY : RbConfig.ruby

require 'mspec'
require 'mspec/utils/script'

CODE_LOADING_DIR = File.expand_path('../../spec/fixtures/code', __dir__)
SpecFailedException = SpecExpectationNotMetError

class NatalieFixMeException < SpecFailedException
end

# Local ruby/spec files still use deprecated assertions.
module MSpec
  def self.deprecate(_what, _replacement)
  end
end

def xit(description, &)
  it(description) { skip 'temporarily disabled' }
end

def specify(description = nil, &)
  it(description, &)
end

def xdescribe(description, &)
  # Register the context so MSpec recognizes it while disabling its examples.
  MSpec.guard
  describe(description, &)
ensure
  MSpec.unguard
end

alias xcontext xdescribe

# Natalie only supports eval of static strings.
if RUBY_ENGINE == 'natalie'
  # Natalie uses 63-bit tagged integers.
  def fixnum_max = (2**62) - 1
  def fixnum_min = -(2**62)

  class VersionGuard
    # SpecVersion ranges support ordered comparison without needing iteration.
    def match?
      Range === @requirement ? @requirement.cover?(@version) : @version >= @requirement
    end
  end

  class MatchYAMLMatcher
    protected

    alias mspec_valid_yaml? valid_yaml?

    def valid_yaml?(value)
      # FIXME: Natalie's YAML.unsafe_load raises on some Ruby-tagged YAML.dump
      # output. Keep these expectations as YAML text until the loader handles
      # those tags. Otherwise MSpec dumps the expected string again.
      return true if value.is_a?(String) && value.start_with?('--- !ruby/')

      mspec_valid_yaml?(value)
    end
  end

  def evaluate(_code, description = 'evaluates Ruby source', &)
    xit(description)
  end
end

alias mspec_ruby_cmd ruby_cmd

def ruby_cmd(code, options = {})
  mspec_ruby_cmd(code, options)
end

def slow_test
  yield if ENV['ENABLE_SLOW_TESTS']
end

# MSpec usually verifies negative mocks after an example. Inside a NATFIXME,
# surface the unexpected call while the guard can still check the exception.
class Object
  alias mspec_should_not_receive should_not_receive

  def should_not_receive(method)
    return mspec_should_not_receive(method) unless MSpec.retrieve(:natalie_fixme)

    stub!(method).and_raise(SpecFailedException.new("Unexpected call to #{method}"))
  end
end

# A marker must still fail with the documented exception and optional message.
# Source strings probe the compiler in a separate process without running the code.
def NATFIXME(description, source = nil, exception: nil, condition: true, message: nil, &body)
  if source.nil?
    raise SpecFailedException, 'NATFIXME requires a block or source string' unless body
  else
    raise SpecFailedException, 'NATFIXME takes either a block or a source string' if body || !source.is_a?(String)
    raise SpecFailedException, 'NATFIXME source requires a compiler diagnostic in message:' unless message

    natalie = RUBY_ENGINE == 'natalie'
    body = -> { ruby_exe(source, options: natalie ? '--emit-llvm' : '-c', args: '2>&1') }
    exception ||= SpecFailedException
    condition &&= natalie
  end

  if (condition || source) && MSpec.current&.state
    MSpec.expectation
    MSpec.actions :expectation, MSpec.current.state
  end
  return body.call unless condition

  exception ||= StandardError
  matches_message =
    case message
    when String
      ->(actual) { actual.include?(message) }
    when Regexp
      ->(actual) { message.match?(actual) }
    when nil
      ->(_) { true }
    else
      raise ArgumentError, 'message must be nil, Regexp or String'
    end

  previous_fixme = MSpec.retrieve(:natalie_fixme)
  previous_mocks = Mock.mocks.values.flatten
  MSpec.store(:natalie_fixme, true)
  begin
    body.call
  rescue SkippedSpecError
    raise
  rescue Exception => error
    candidates = [error]
    if (failure = RaiseErrorMatcher::FAILURE_MESSAGE_FOR_EXCEPTION.delete(error))
      candidates << SpecFailedException.new([*failure, "#{error.class}: #{error.message}"].join("\n"))
    end
    if candidates.any? { |candidate| candidate.is_a?(exception) && matches_message.call(candidate.message) }
      # A known failure can interrupt the block before it reaches its mocks.
      (Mock.mocks.values.flatten - previous_mocks).each(&:any_number_of_times)
      return
    end

    captured = candidates.find { |candidate| candidate.is_a?(exception) }
    if captured
      raise NatalieFixMeException,
            "Issue hidden by NATFIXME marker message is incorrect (should be #{message.inspect} but was #{captured.message.inspect})"
    end
    raise NatalieFixMeException,
          "Issue hidden by NATFIXME marker class is incorrect. Expected #{exception}, was #{error.class}"
  else
    if RUBY_ENGINE == 'natalie'
      raise NatalieFixMeException, "Issue has been fixed, please remove or update the NATFIXME marker: #{description}"
    end
  ensure
    MSpec.store(:natalie_fixme, previous_fixme)
  end
end

unless ENV['MSPEC_RUNNER']
  # Preserve the receiver of statically compiled blocks. Some specs define
  # methods or constants in the context where their blocks were created.
  class NatalieSpecEnvironment
    def instance_exec(&example)
      example.call
    end
  end

  extend MSpecMatchers
  def self.include(*modules_or_values)
    if !MSpec.current&.state && modules_or_values.all? { |value| value.is_a?(Module) }
      return Object.include(*modules_or_values)
    end

    IncludeMatcher.new(*modules_or_values)
  end
  MSpec.store(:env, NatalieSpecEnvironment.new)

  class NatalieYamlFormatter < YamlFormatter
    def finish
      super
      print "skipped: #{MSpec.skips.size}\n"
    end
  end

  format = ARGV[ARGV.index('-f') + 1] if ARGV.include?('-f')
  output = ARGV[ARGV.index('-o') + 1] if ARGV.include?('-o')
  formatter =
    case format
    when nil, 'default', 'd', 'dot', 'dotted'
      DottedFormatter.new(output)
    when 's', 'spec', 'specdoc'
      SpecdocFormatter.new(output)
    when 'y', 'yaml'
      NatalieYamlFormatter.new(output)
    else
      abort "Unknown spec formatter: #{format}"
    end

  MSpec.formatter = formatter
  formatter.register
  MSpec.actions :start
  MSpec.actions :load

  runner_pid = Process.pid
  at_exit do
    next unless Process.pid == runner_pid

    MSpec.actions :finish
    if ENV['NATALIE_SPEC_STATS'] == '1'
      tally = formatter.tally.counter
      skipped = MSpec.skips.size
      passed = [tally.examples - tally.failures - tally.errors - skipped, 0].max
      puts "Natalie spec counts: #{passed} passed, #{tally.failures} failed, #{tally.errors} errored, #{skipped} skipped"
    end
    exit MSpec.exit_code if MSpec.exit_code != 0 && !$!
  end
end
