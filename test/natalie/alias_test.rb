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
