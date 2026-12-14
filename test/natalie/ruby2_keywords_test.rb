require_relative '../spec_helper'

describe '#ruby2_keywords' do
  it 'does not capture self when used as a method' do
    x = 9
    klass =
      Class.new do
        define_method(:plain, ->(*) { [self, x] })
        define_method(:wrapped, ->(*) { [self, x] }.ruby2_keywords)
      end
    obj = klass.new
    obj.wrapped.first.should == obj
    obj.wrapped.last.should == 9
    obj.plain.should == obj.wrapped
  end

  it 'preserves the assigned value when a splatted setter receives keywords' do
    writer = Object.new
    def writer.[]=(*args, **keywords)
      @received = [args, keywords]
    end

    marked = Hash.ruby2_keywords_hash(a: 1)
    result = (writer[*[8]] = marked)

    result.should.equal?(marked)
    writer.instance_variable_get(:@received).should == [[8], { a: 1 }]
  end
end
