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
