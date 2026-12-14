require 'timeout'
require_relative 'spec_harness'

module CompareRubies
  SPEC_TIMEOUT = ENV.fetch('SPEC_TIMEOUT', '240').to_i
  NAT_BINARY = ENV.fetch('NAT_BINARY', 'bin/natalie')

  def run_nat(path, *args, compiler_flags: [])
    flags = %w[--build-dir=test/build --build-quietly -I test/support]
    flags.concat(SpecHarness.flags)
    flags.concat(compiler_flags)
    flags << '-rspec' if path.end_with?('_spec.rb')
    out_nat = sh("#{NAT_BINARY} #{flags.join(' ')} #{path} #{args.join(' ')} 2>&1")
    puts out_nat unless $?.success?
    expect($?).must_be :success?
    out_nat
  end

  def run_ruby(path, *args)
    out_ruby = sh("ruby -I test/support #{path} #{args.join(' ')} 2>&1")
    puts out_ruby unless $?.to_i == 0
    expect($?).must_be :success?
    out_ruby
  end

  def run_both_and_compare(path, *args)
    out_nat = run_nat(path, *args)
    out_ruby = run_ruby(path, *args)
    if path.start_with?('test/natalie/')
      [out_nat, out_ruby].each do |output|
        output.sub!(/^Finished in \d+\.\d+ seconds\n/, '')
        output.sub!(/^(\d+ files?, \d+ examples?), \d+ expectations?, /, '\\1, ')
      end
    end
    expect(out_nat).must_equal(out_ruby)
  end

  def sh(command)
    Timeout.timeout(SPEC_TIMEOUT, nil, "execution expired running: #{command}") { `#{command}` }
  end
end
