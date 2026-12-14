require 'minitest/autorun'
require 'json'
require 'open3'
require 'rbconfig'
require 'tmpdir'
require_relative '../support/spec_harness'

class SpecRunnerTest < Minitest::Test
  ROOT = File.expand_path('../..', __dir__)
  RUNNER = File.join(ROOT, 'tools/llvm_spec_runner.rb')

  parallelize_me!

  def run_fixture(code, *options)
    Dir.mktmpdir('natalie-spec-runner-test') do |dir|
      file = File.join(dir, 'fixture_spec.rb')
      report = File.join(dir, 'report.json')
      File.write(file, "require #{File.join(ROOT, 'spec/spec_helper').inspect}\n#{code}")
      stdout, stderr, status =
        Open3.capture3(
          RbConfig.ruby,
          RUNNER,
          *SpecHarness.flags,
          '--jobs=1',
          '--report',
          report,
          *options,
          file,
          chdir: ROOT,
        )
      yield JSON.parse(File.read(report)), stdout, stderr, status
    end
  end

  def test_successful_examples_are_counted_once
    run_fixture("describe('runner') { it('passes') { nil.should.nil? } }") do |report, _, stderr, status|
      assert status.success?, stderr
      assert_equal({ 'passed' => 1 }, report.fetch('summary'))
      assert_equal 1, report.fetch('passed_examples')
      assert_equal %w[llvm], report.fetch('backends')
    end
  end

  def test_child_ruby_programs_use_the_selected_backend
    run_fixture(<<~'RUBY') do |report, _, stderr, status|
      describe 'runner children' do
        it 'selects the child backend' do
          source = ruby_exe('puts 42', options: '-d code')
          puts source
          source.empty?.should == false
          ruby_exe('warn "child diagnostic"', args: '2>&1').should == "child diagnostic\n"
        end
      end
    RUBY
      assert status.success?, stderr
      assert_equal({ 'passed' => 1 }, report.fetch('summary'), JSON.pretty_generate(report))
      runs = report.fetch('results').first.fetch('runs')
      assert_includes runs.fetch('llvm').fetch('stdout'), 'define i32 @nat_llvm_eval'
      refute_includes runs.fetch('llvm').fetch('stdout'), '#include'
      assert_equal 1, report.fetch('passed_examples')
    end
  end

  def test_natfixme_source_checks_compilation_without_executing_source
    run_fixture(<<~'RUBY') do |report, _, stderr, status|
      describe 'source markers' do
        it 'recognizes a compiler error' do
          NATFIXME 'invalid source', <<~'SOURCE', message: 'syntax error'
            def broken(
          SOURCE
        end

        it 'only compiles when the condition is false' do
          NATFIXME 'inactive marker', <<~'SOURCE', condition: false, message: 'unused'
            raise 'the compiler probe should not run this'
          SOURCE
        end
      end
    RUBY
      assert status.success?, stderr
      assert_equal 2, report.fetch('passed_examples'), JSON.pretty_generate(report)
    end
  end

  def test_natfixme_source_reports_resolved_and_changed_failures
    run_fixture(<<~'RUBY') do |report, _, _, status|
      describe 'outdated source markers' do
        it 'reports successful compilation' do
          NATFIXME 'resolved compiler gap', <<~'SOURCE', message: 'old diagnostic'
            raise 'this is only a runtime error'
          SOURCE
        end

        it 'reports a different compiler diagnostic' do
          NATFIXME 'changed compiler gap', <<~'SOURCE', message: 'old diagnostic'
            def broken(
          SOURCE
        end
      end
    RUBY
      assert_equal 1, status.exitstatus
      run = report.fetch('results').first.fetch('runs').fetch('llvm')
      assert_includes run.fetch('stdout'),
                      'please remove or update the NATFIXME marker: resolved compiler gap',
                      run.fetch('stderr')
      assert_includes run.fetch('stdout'), 'Issue hidden by NATFIXME marker message is incorrect'
      assert_includes run.fetch('stdout'), 'syntax error'
    end
  end

  def test_deadlines_are_reported_as_failures
    run_fixture('sleep 10', '--backend=llvm', '--timeout=0.01') do |report, _, _, status|
      assert_equal 1, status.exitstatus
      result = report.fetch('results').first.fetch('runs').fetch('llvm')
      assert result.fetch('timed_out')
      refute result.fetch('success')
      assert_equal 0, report.fetch('passed_examples')
    end
  end

  def test_build_directory_is_used_by_parent_and_child_compilers
    Dir.mktmpdir('natalie-runner-cache') do |cache|
      run_fixture(<<~'RUBY', "--build-dir=#{cache}") do |report, _, stderr, status|
        describe 'cached runner' do
          it 'compiles its child' do
            ruby_exe('puts 42').should == "42\n"
          end
        end
      RUBY
        assert status.success?, stderr
        assert_equal({ 'passed' => 1 }, report.fetch('summary'))
        objects = Dir[File.join(cache, 'llvm', 'llvm', '*', 'executable', 'main.o')]
        assert_equal 2, objects.size
        refute Dir.exist?(File.join(cache, 'cpp'))
      end
    end
  end
end
