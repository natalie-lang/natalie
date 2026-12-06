# skip-ruby

require_relative '../spec_helper'

$c_extension_fixture_fail_initialization = true
begin
  require_relative '../support/c_extension/bridge'
rescue RuntimeError => error
  failed_setup = error.message
end
loaded = require_relative '../support/c_extension/bridge'

describe 'C extension calls' do
  it 'loads dependencies in initializer order and retries after an exception' do
    failed_setup.should == 'extension setup failed'
    loaded.should == true
    CExtensionFixture::SETUP_RESULT.should == 4
    (require_relative '../support/c_extension/bridge').should == false
  end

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
