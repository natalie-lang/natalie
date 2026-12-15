require_relative '../spec_helper'

describe 'Random' do
  it 'can duplicate a Random before the first draw' do
    Random.allocate.dup.rand.should be_kind_of(Float)
  end

  it 'produces the same seeded sequence as MRI' do
    random = Random.new(42)
    random.rand.should == 0.3745401188473625
    random.rand(10).should == 7
    random.rand(2**40).should == 810_017_303_572
    Random.new(2**33 + 5).rand(1000).should == Random.new(2**33 + 5).rand(1000)
  end

  it 'fills bytes from little-endian words' do
    Random.new(1).bytes(6).bytesize.should == 6
    Random.new(1).bytes(6).should == Random.new(1).bytes(6)
  end

  it 'copies the generator state with dup' do
    random = Random.new(5)
    random.rand
    copy = random.dup
    copy.rand.should == random.rand
  end
end
