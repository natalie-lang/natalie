# skip-ruby
# Proc#refined requires Ruby 4.1, newer than the host Ruby.
require_relative '../spec_helper'

describe 'Proc#refined equality' do
  it 'uses the original block and ordered modules as the hash key' do
    first = Module.new
    second = Module.new
    body = proc { :ok }
    combined = body.refined(first, second)
    chained = body.dup.refined(first).refined(second)

    lookup = { combined => :found }
    combined.call
    GC.start
    combined.should == chained
    combined.hash.should == chained.hash
    lookup[chained].should == :found
    combined.should_not == body.refined(second, first)
    combined.should_not == body.refined(first, second, second)
    combined.should_not == proc { :ok }.refined(first, second)
  end
end

describe 'Proc#refined activation' do
  it 'keeps nested blocks from changing the inherited refinements' do
    provider = Module.new
    nested = proc { proc { using provider } }.refined(provider).call
    -> { Module.new.module_eval(&nested) }.should.raise(RuntimeError, /not permitted in a proc with refinements/)
  end
end

module ProcRefinedCapture
  module Base
    refine String do
      def greeting
        :base
      end
    end
  end

  module Extra
    refine String do
      def greeting
        :extra
      end
    end
  end

  using Base
  value = 'hello'
  BODY = proc { value.greeting }
end

describe 'Proc#refined with captured locals' do
  it 'keeps its own refinements when the enclosing scope uses another provider' do
    body = ProcRefinedCapture::BODY
    body.refined(ProcRefinedCapture::Extra).call.should == :extra
    body.call.should == :base
  end
end
