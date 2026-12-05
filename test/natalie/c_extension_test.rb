# skip-ruby

require_relative '../spec_helper'
require 'natalie/inline'
require_relative '../support/c_extension/bridge.c'

class CExtensionFixture
end

__rust_call__('nat_test_c_extension_init', CExtensionFixture)

describe 'C extension calls' do
  it 'traces Ruby values from C typed data, including subclass instances' do
    subclass = Class.new(CExtensionFixture)
    object = Fiber.new { subclass.new(String.new('only referenced by C data')) }.resume
    GC.start
    object.value.should == 'only referenced by C data'
  end

  it 'calls back to Ruby and restores the outer C frame' do
    CExtensionFixture.twice(-> { CExtensionFixture.twice(-> { 2 }) }).should == 8
  end

  it 'returns uncaught callback exceptions through the checked Ruby call' do
    -> { CExtensionFixture.twice(-> { raise 'callback' }) }.should raise_error(RuntimeError, 'callback')
  end

  it 'handles an exception after a fiber switches and returns to the original C frame' do
    inner =
      Fiber.new do
        CExtensionFixture.twice(
          -> do
            Fiber.yield :waiting
            raise 'resumed'
          end,
        )
      end
    CExtensionFixture.protect(inner).should == :waiting
    CExtensionFixture.twice(-> { 2 }).should == 4
    CExtensionFixture.protect(inner).message.should == 'resumed'
  end

  it 'allows a Ruby callback to wait for another thread running C' do
    callback = -> { Thread.new { CExtensionFixture.twice(-> { 2 }) }.value }
    CExtensionFixture.twice(callback).should == 8
  end
end
