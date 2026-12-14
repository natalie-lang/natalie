require 'fileutils'
require_relative 'nat_binary'

module SpecHarness
  def self.build
    FileUtils.mkdir_p('build/test')
    # Require the harness at top level, just as -rspec does in standalone runs.
    system(
      NAT_BINARY,
      '--compilation-type=shared-object',
      '--build-dir=test/build',
      '--build-quietly',
      '-c',
      'build/test/mspec.so',
      '-Itest/support',
      '-rmspec_setup',
      '-e',
      'nil',
      exception: true,
    )
    @precompiled = true
  end

  def self.flags
    @precompiled ? %w[-Itest/support/precompiled] : []
  end
end
