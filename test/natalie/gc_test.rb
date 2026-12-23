# skip-ruby

require_relative '../spec_helper'
require_relative '../support/rust_extension/gc_probe.rs'

class GCProbe
end

def gc_probe_collected? = rust_call!('nat_test_gc_probe_collected')

describe 'GC' do
  it 'reports live heap slots through a hash or a statistic name' do
    stats = { existing: true }
    GC.stat(stats).should equal(stats)
    stats[:existing].should == true
    stats[:heap_live_slots].should > 0
    GC.stat(:heap_live_slots).should > 0
    GC.stat[:heap_live_slots].should > 0
    -> { GC.stat(:no_such_statistic) }.should raise_error(ArgumentError, 'unknown key: no_such_statistic')
    -> { GC.stat(nil) }.should raise_error(TypeError, 'non-hash or symbol given')
  end

  def create_object
    gc_probe_collected?
    rust_call!('nat_test_gc_probe', GCProbe)
    nil
  end

  def register_finalizer(callback)
    target = Object.new
    ObjectSpace.define_finalizer(target, callback)
    target.object_id
  end

  it 'defers finalizers until outside a critical section and tolerates nested collection' do
    lock = Mutex.new
    events = []
    callback =
      proc do |id|
        lock.synchronize do
          GC.start
          events << id
        end
      end
    id =
      lock.synchronize do
        # A finished fiber keeps the raw target pointer off the collecting stack.
        object_id = Fiber.new { register_finalizer(callback) }.resume
        GC.start
        events.should == []
        object_id
      end
    GC.start
    GC.start
    events.should == [id]
  end

  def copy_finalizers(callback)
    source = Object.new
    ObjectSpace.define_finalizer(source, callback)
    duplicate = source.dup
    clone = source.clone
    ObjectSpace.undefine_finalizer(source)
    [duplicate.object_id, clone.object_id]
  end

  it 'copies finalizers to independent registrations with the new object IDs' do
    events = []
    callback = proc { |id| events << id }
    ids = Fiber.new { copy_finalizers(callback) }.resume
    GC.start
    events.sort.should == ids.sort
  end

  def register_callbacks(events)
    target = Object.new
    ObjectSpace.define_finalizer(target, record_collection(events, :first))
    ObjectSpace.define_finalizer(target, record_collection(events, :second))
    nil
  end

  def record_collection(events, tag)
    proc do
      GC.start
      events << tag
    end
  end

  it 'retains pending callbacks across worker and nested collections' do
    events = []
    Fiber.new { register_callbacks(events) }.resume
    Thread.new { GC.start }.join
    GC.start
    events.should == %i[first second]
  end

  describe '.start' do
    it 'collects unreachable objects' do
      # Keep the probe address off the stack that will run the collector.
      Fiber.new { create_object }.resume
      gc_probe_collected?.should == false
      GC.start
      gc_probe_collected?.should == true
    end

    it 'accepts collection hints and rejects unknown keywords and positional hashes' do
      GC.start(full_mark: false, immediate_mark: false, immediate_sweep: false).should be_nil
      -> { GC.start(other: true) }.should raise_error(ArgumentError, 'unknown keyword: :other')
      -> { GC.start({ full_mark: true }) }.should raise_error(
                   ArgumentError,
                   'wrong number of arguments (given 1, expected 0)',
                 )
    end
  end

  it 'keeps objects built from private allocation batches alive across worker collections and thread exit' do
    threads =
      Array.new(4) do |worker|
        Thread.new do
          Array.new(325) do |i|
            GC.start if i == 1 || i == 300
            [worker, { i => "worker #{worker} item #{i}" }]
          end
        end
      end
    rows = threads.map(&:value)
    GC.start
    rows.each_with_index do |items, worker|
      items.each_with_index { |item, i| item.should == [worker, { i => "worker #{worker} item #{i}" }] }
    end
  end

  it 'preserves interleaved survivors when refilling partially occupied blocks' do
    rows = Array.new(513) { |i| [i, i.to_s] }
    3.times do |round|
      rows.each_index { |i| rows[i] = nil if i % 3 == round }
      GC.start
      rows.each_index { |i| rows[i] ||= [i, i.to_s] }
    end
    GC.start
    rows.should == Array.new(513) { |i| [i, i.to_s] }
  end

  it 'keeps survivors when workers reuse blocks between automatic and explicit collections' do
    workers =
      Array.new(4) do |worker|
        Thread.new do
          saved = []
          12_000.times do |i|
            row = [worker, { i => "worker #{worker} item #{i}" * 4 }]
            saved << row if i % 500 == 0
            GC.start if worker == 0 && i == 8_000
          end
          saved
        end
      end
    rows = workers.map(&:value)
    GC.start
    rows.each_with_index do |saved, worker|
      saved.should == Array.new(24) { |n| [worker, { n * 500 => "worker #{worker} item #{n * 500}" * 4 }] }
    end
  end

  describe '.enable and .disable' do
    it 'control automatic garbage collection' do
      GC.disable
      # Use several probes on a finished fiber so one conservatively retained
      # address cannot hide an automatic collection.
      Fiber
        .new do
          8.times { create_object }
          nil
        end
        .resume
      gc_probe_collected?.should == false

      100_000.times { Object.new }
      gc_probe_collected?.should == false

      GC.enable
      collected =
        3.times.any? do
          # Backing buffers create collection pressure even when other heap size classes have free slots.
          512.times { 'x' * 256 * 1024 }
          gc_probe_collected?
        end
      collected.should == true
    ensure
      GC.enable
    end
  end

  it 'retains a constant value and reclaims it once the constant is removed' do
    gc_probe_collected?
    # Keep references from registration and removal off the stack that will
    # run the collector.
    Fiber
      .new do
        Object.const_set(:GCConstantProbe, rust_call!('nat_test_gc_probe', GCProbe))
        nil
      end
      .resume
    3.times { GC.start }
    gc_probe_collected?.should == false

    Fiber
      .new do
        Object.send(:remove_const, :GCConstantProbe)
        nil
      end
      .resume
    3.times { GC.start }
    gc_probe_collected?.should == true
  ensure
    Object.send(:remove_const, :GCConstantProbe) if Object.const_defined?(:GCConstantProbe)
  end

  it 'traces a wide object graph from a suspended fiber' do
    fiber =
      Fiber.new do
        children = Array.new(1024) { |index| "child #{index}" }
        Fiber.yield
        children
      end

    fiber.resume
    GC.start
    fiber.resume.should == Array.new(1024) { |index| "child #{index}" }
  end

  it 'marks shared children and cycles from multiple roots on a large live heap' do
    left = []
    right = []
    6_000.times do |i|
      child = ["child #{i}", left, right]
      left << [child]
      right << { child: child }
    end
    # The first collection establishes the live size for the next one.
    2.times { GC.start }
    intact =
      left.each_index.all? do |i|
        child = left[i].first
        child.equal?(right[i][:child]) && child[1].equal?(left) && child[2].equal?(right) && child.first == "child #{i}"
      end
    intact.should == true
  end

  it 'collects under allocation pressure without waiting for the main thread' do
    GC.start
    Fiber.new { 8.times { create_object } }.resume
    collected =
      Thread
        .new do
          # Cross the backing allocation threshold and the next heap check.
          320.times { 'x' * 262_144 }
          2_000.times { Object.new }
          gc_probe_collected?
        end
        .value
    collected.should == true
  end

  it 'resumes worker threads after collecting' do
    ready = Queue.new
    release = Queue.new
    worker =
      Thread.new do
        ready << true
        release.pop
      end
    ready.pop

    GC.start
    release << :resumed
    worker.value.should == :resumed
  ensure
    worker&.kill
    worker&.join
  end
end
