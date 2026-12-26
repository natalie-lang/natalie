# skip-ruby
# Natalie dispatches BER integer operations through Ruby sends; exercise their exit propagation.
require_relative '../spec_helper'

describe 'String#unpack BER integer callbacks' do
  it 'preserves exceptions from integer operations' do
    source = "\x81" * 17 + "\x01"
    %i[<< |].each do |operation|
      original = Integer.instance_method(operation)
      error = RuntimeError.new('unpack callback')
      caught =
        begin
          Integer.define_method(operation) { |_| raise error }
          source.unpack('w*')
        rescue RuntimeError => raised
          raised
        ensure
          Integer.define_method(operation, original)
        end
      caught.should equal(error)
    end
  end

  it 'propagates throws and runs ensure when an integer operation exits' do
    source = "\x81" * 17 + "\x01"
    %i[<< |].each do |operation|
      original = Integer.instance_method(operation)
      ensured = false
      result =
        catch(:unpack_callback) do
          begin
            Integer.define_method(operation) { |_| throw :unpack_callback, :escaped }
            source.unpack('w*')
          ensure
            Integer.define_method(operation, original)
            ensured = true
          end
        end
      result.should == :escaped
      ensured.should == true
    end
  end
end
