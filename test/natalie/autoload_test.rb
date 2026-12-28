require_relative '../spec_helper'

$LOAD_PATH << File.expand_path('../support', __dir__)

module Foo
  ExistingNil = nil
  ExistingFalse = false
  autoload :ExistingNil, 'autoload/query'
  autoload :ExistingFalse, 'autoload/query'
  autoload :Simple, 'autoload/simple'
  autoload :Nested, 'autoload/nested'
  autoload :Missing, 'autoload/missing'
  autoload :Query, 'autoload/query'
  autoload :SameFile1, 'autoload/same_file'
  autoload :SameFile2, 'autoload/same_file'
  autoload :Removable, 'autoload/query'
  autoload :Retry, 'autoload/retry'
  autoload :Partial, 'autoload/partial'
  autoload :ThrowFirst, 'autoload/throw_first'
  autoload :Early, 'autoload/early'

  def self.pending_query
    Kernel.autoload?(:Query)
  end
end

describe 'autoload' do
  it 'preserves existing constants, including nil and false values' do
    Foo.autoload?(:ExistingNil).should == nil
    Foo.autoload?(:ExistingFalse).should == nil
    Foo::ExistingNil.should == nil
    Foo::ExistingFalse.should == false
  end

  it 'returns nil when an unloaded registration is removed' do
    Foo.send(:remove_const, :Removable).should == nil
    Foo.autoload?(:Removable).should == nil
  end

  it 'retains the registration and retries a file that raised before assignment' do
    -> { Foo::Retry }.should raise_error(RuntimeError, 'autoload first attempt')
    Foo.autoload?(:Retry).should == 'autoload/retry'
    GC.start
    Foo.const_get(:Retry).should == :loaded
    $autoload_retry_attempts.should == 2
    Foo.autoload?(:Retry).should == nil
    require('autoload/retry').should == false
  end

  it 'retries even when a failing file had assigned the constant' do
    -> { Foo.const_get(:Partial) }.should raise_error(RuntimeError, 'autoload after assignment')
    Foo.autoload?(:Partial).should == 'autoload/partial'
    path = File.expand_path('../support/autoload/partial.rb', __dir__)
    $LOADED_FEATURES.should_not include(path)
    Foo::Partial.should == 2
    $autoload_partial_attempts.should == 2
    Foo.autoload?(:Partial).should == nil
  end

  it 'restores the registration and propagates a throw with its original value' do
    $autoload_throw_value = Object.new
    result = catch(:autoload_exit) { Foo::ThrowFirst }

    result.should equal($autoload_throw_value)
    Foo.autoload?(:ThrowFirst).should == 'autoload/throw_first'
    Foo::ThrowFirst.should == :loaded
    $autoload_throw_attempts.should == 2
  end

  it 'handles a return through ensure as a successful load' do
    Foo::Early.should == :loaded
    $autoload_early_ensure.should == true
    require('autoload/early').should == false
  end

  it 'loads the file when the constant is referenced' do
    $foo_simple_loaded.should == nil
    Foo::Simple.should be_an_instance_of(Class)
    $foo_simple_loaded.should == true
  end

  it 'preserves a previously autoloaded constant when registered again' do
    original = Foo::Simple
    Foo.module_eval { autoload :Simple, 'autoload/simple' }
    Foo::Simple.should equal(original)
    Foo.autoload?(:Simple).should == nil
  end

  it 'searches up the module hierarchy for the constant' do
    $foo_nested_loaded.should == nil
    Foo::Nested.should be_an_instance_of(Class)
    Foo::Nested::A.should be_an_instance_of(Class)
    Foo::Nested::A.superclass.should == Foo::UpALevel
    $foo_nested_loaded.should == true
  end

  it 'can load more than one constant from the same file' do
    $same_file_loaded.should == nil
    Foo::SameFile2.should be_an_instance_of(Class)
    Foo::SameFile1.should be_an_instance_of(Class)
    $same_file_loaded.should == 1 # should only execute the file once
  end

  it 'raises an error when the file does not define the constant' do
    $missing_loaded.should == nil
    -> { Foo::Missing }.should raise_error(NameError, /uninitialized constant Foo::Missing/)
    $missing_loaded.should == true
  end
end

describe 'Kernel.autoload?' do
  it 'queries the lexical module of the caller' do
    Foo.pending_query.should == 'autoload/query'
    Kernel.autoload?(:Query).should == nil
  end
end

describe 'Module#autoload?' do
  it 'returns the path when the constant name is yet to be autoload' do
    Foo.autoload?(:Query).should == 'autoload/query'
    Foo.autoload?('Query').should == 'autoload/query'
    Foo::Query.should be_an_instance_of(Class)
  end

  it 'returns nil once the constant is loaded' do
    Foo.autoload?(:Query).should == nil
  end

  it 'raises a TypeError for other kinds of arguments' do
    -> { Foo.autoload?(1) }.should raise_error(TypeError, '1 is not a symbol nor a string')
    -> { Foo.autoload?(nil) }.should raise_error(TypeError, 'nil is not a symbol nor a string')
  end
end
