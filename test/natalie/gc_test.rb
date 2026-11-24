# skip-ruby

require_relative '../spec_helper'
require 'natalie/inline'
require_relative '../support/gc_helpers.cpp'

__function__ 'GC_create_probe', [], 'void'
__function__ 'GC_create_constant_probe', [], 'void'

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
  end

  describe '.enable and .disable' do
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

  it 'traces an object held by a constant' do
    $gc_ran = false
    __call__('GC_create_constant_probe')
    3.times { GC.start }
    $gc_ran.should == false
  ensure
    Object.send(:remove_const, :GCConstantProbe)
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
end
