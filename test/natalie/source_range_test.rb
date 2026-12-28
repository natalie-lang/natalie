# skip-ruby
# Ruby::SourceRange requires Ruby 4.1, newer than the host Ruby.
require_relative '../spec_helper'

describe 'Ruby::SourceRange' do
  it 'keeps coordinates for copied and refined blocks' do
    body = -> { :value }
    [body.dup, body.clone, body.refined(Module.new)].each do |copy|
      copy.source_range.inspect.should == body.source_range.inspect
    end
  end

  it 'exposes frozen paths and rejects direct construction and copying' do
    range = proc {}.source_range
    range.path.frozen?.should == true
    range.absolute_path.frozen?.should == true
    -> { Ruby::SourceRange.new }.should.raise(NoMethodError)
    -> { Ruby::SourceRange.allocate }.should.raise(TypeError)
    -> { range.dup }.should.raise(TypeError)
  end

  it 'distinguishes a literal eval from the enclosing source file' do
    range = eval('proc { 42 }').source_range
    range.absolute_path.should == nil
    range.path.should == "(eval at #{__FILE__}:#{__LINE__ - 2})"
    range.start_column.should == 5
  end

  it 'returns nil for a Symbol proc' do
    :to_s.to_proc.source_range.should == nil
  end
end
