require 'fileutils'
require 'tmpdir'
require_relative 'nat_binary'

module SpecHarness
  def self.build
    FileUtils.mkdir_p('build/test')
    # Publish only a finished library. The build/test/mspec.so suffix
    # determines the exported initializer name used by the loader.
    Dir.mktmpdir('mspec-', 'build/test') do |directory|
      library = File.join(directory, 'build/test/mspec.so')
      FileUtils.mkdir_p(File.dirname(library))
      # Require the harness at top level, just as -rspec does in standalone runs.
      system(
        NAT_BINARY,
        '--compilation-type=shared-object',
        '--build-dir=test/build',
        '--build-quietly',
        '-c',
        library,
        '-Itest/support',
        '-rmspec_setup',
        '-e',
        'nil',
        exception: true,
      )
      File.rename(library, 'build/test/mspec.so')
    end
    @precompiled = true
  end

  def self.flags
    @precompiled ? %w[-Itest/support/precompiled] : []
  end
end
