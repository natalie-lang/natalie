# frozen_string_literal: true

require_relative '../spec_helper'

describe 'frozen string' do
  it 'keeps a cached literal alive when only its object ID escapes' do
    klass =
      Class.new do
        def literal
          'kept by the frozen string cache'
        end
      end
    receiver = klass.new
    id = receiver.literal.object_id
    5.times { GC.start }
    receiver.literal.object_id.should == id
  end

  it 'does not produce a compilation error if it contains C++ comment delimiters' do
    ['foo // bar', 'foo /* bar */'].each do |s|
      # ensure each string is "used" by testing *something*
      s.should =~ /foo/
    end
  end
end
