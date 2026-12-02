require_relative '../spec_helper'

describe 'global aliases' do
  it 'should create a new global if the alias destination does not exist' do
    code = <<~RUBY
      alias $foo $bar
      $bar = 'bar'
      puts $foo
    RUBY
    ruby_exe(code).should == "bar\n"
  end

  it 'keeps the shared value alive when an alias is redirected' do
    $global_alias_original = nil
    alias $global_alias_redirected $global_alias_original
    alias $global_alias_remaining $global_alias_original

    $global_alias_redirected = false
    $global_alias_original.should == false
    defined?($global_alias_redirected).should == 'global-variable'

    $global_alias_remaining = ['kept by the original global']
    $global_alias_other = ['kept by the new global']
    alias $global_alias_redirected $global_alias_other
    GC.start

    $global_alias_remaining.should equal($global_alias_original)
    $global_alias_remaining.should == ['kept by the original global']
    $global_alias_redirected.should equal($global_alias_other)
    $global_alias_redirected.should == ['kept by the new global']
    global_variables.should include(:$global_alias_remaining, :$global_alias_redirected)
  end
end

describe 'method aliases' do
  it 'rejects aliases on frozen classes before looking up the original method' do
    klass =
      Class.new do
        def original
          :original
        end
      end
    klass.freeze
    events = []

    -> do
      klass.class_eval do
        begin
          alias rejected missing_method
        ensure
          events << :ensured
        end
      end
    end.should raise_error(FrozenError)

    -> { klass.alias_method(:also_rejected, :original) }.should raise_error(FrozenError)
    events.should == [:ensured]
    klass.instance_methods(false).sort.should == [:original]
  end
end
