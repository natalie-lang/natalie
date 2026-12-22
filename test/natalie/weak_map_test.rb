# skip-ruby

require_relative '../spec_helper'

describe 'WeakMap collection' do
  it 'drops entries when either the key or the value dies' do
    map = ObjectSpace::WeakMap.new
    live_key = Object.new
    live_value = Object.new
    map[:live] = live_value

    Fiber
      .new do
        map[Object.new] = live_value
        map[live_key] = Object.new
        nil
      end
      .resume

    GC.start

    map.keys.should == [:live]
    map[:live].should.equal?(live_value)
    map.key?(live_key).should == false
  end

  it 'visits new entries in insertion order during iteration' do
    map = ObjectSpace::WeakMap.new
    map[:first] = 1
    map[:second] = 2
    seen = []

    map.each do |key, value|
      seen << [key, value]
      if key == :first
        map.delete(:second)
        map[:third] = 3
        map[:second] = 4
      end
    end

    seen.should == [[:first, 1], [:third, 3], [:second, 4]]
  end
end
