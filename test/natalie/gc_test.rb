# skip-ruby

require_relative '../spec_helper'
require 'natalie/inline'
require_relative '../support/gc_helpers.cpp'

__function__ 'GC_create_probe', [], 'void'
__function__ 'GC_create_constant_probe', [], 'void'
__function__ 'GC_remove_constant_probe', [], 'void'
__function__ 'GC_check_disabled_scope', [], 'void'
__function__ 'GC_check_failed_mark', [], 'void'

describe 'GC' do
  def create_object
    $gc_ran = false
    # The native probe sets $gc_ran when it becomes unreachable and is collected.
    __call__('GC_create_probe')
  end

  describe '.start' do
    it 'collects unreachable objects' do
      create_object
      $gc_ran.should == false
      GC.start
      $gc_ran.should == true
    end

    it 'accepts collection hints and rejects unknown keywords and positional hashes' do
      GC.start(full_mark: false, immediate_mark: false, immediate_sweep: false).should be_nil
      -> { GC.start(other: true) }.should raise_error(ArgumentError, 'unknown keyword: :other')
      -> { GC.start({ full_mark: true }) }.should raise_error(
                   ArgumentError,
                   'wrong number of arguments (given 1, expected 0)',
                 )
    end
  end

  describe '.enable and .disable' do
    it 'restores the previous state after a native disable scope exits' do
      __call__('GC_check_disabled_scope')
    end

    it 'control automatic garbage collection' do
      create_object
      $gc_ran.should == false

      GC.disable
      100_000.times { Object.new }
      $gc_ran.should == false

      GC.enable
      10_000.times { Object.new }
      $gc_ran.should == true
    end
  end

  it 'retains a constant value and reclaims it once the constant is removed' do
    $gc_ran = false
    # Keep native references from registration and removal off the stack
    # that will run the collector.
    Fiber.new { __call__('GC_create_constant_probe') }.resume
    3.times { GC.start }
    $gc_ran.should == false

    Fiber.new { __call__('GC_remove_constant_probe') }.resume
    3.times { GC.start }
    $gc_ran.should == true
  ensure
    __call__('GC_remove_constant_probe')
  end

  it 'traces a wide object graph from a suspended fiber' do
    fiber =
      Fiber.new do
        children = Array.new(1024) { |index| "child #{index}" }
        Fiber.yield
        children
      end

    fiber.resume
    GC.start
    fiber.resume.should == Array.new(1024) { |index| "child #{index}" }
  end

  it 'resumes worker threads and can collect again after tracing raises' do
    ready = Queue.new
    release = Queue.new
    worker =
      Thread.new do
        ready << true
        release.pop
      end
    ready.pop

    __call__('GC_check_failed_mark')
    release << :resumed
    worker.value.should == :resumed
  ensure
    worker&.kill
    worker&.join
  end
end
