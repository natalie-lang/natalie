require 'minitest/autorun'
require 'tmpdir'
require_relative '../../lib/natalie/compiler/program_cache'
require_relative '../../lib/natalie/compiler/compile_error'
require_relative '../../lib/natalie/compiler/gem_resolver'
require_relative '../../lib/natalie/compiler/rubygems_cache'

class ObjectCacheTest < Minitest::Test
  Cache = Natalie::Compiler::LlvmBackend::ObjectCache

  class TestCache < Cache
    attr_accessor :available_bytes
  end

  class FakeNative
    attr_reader :calls
    def initialize
      @calls = 0
    end

    def cache_key = 'target'
    def emit_object(source, output)
      @calls += 1
      File.binwrite(output, source)
    end
  end

  def test_reuse_and_eviction_under_disk_pressure
    Dir.mktmpdir do |dir|
      native = FakeNative.new
      output = File.join(dir, 'program')
      cache = TestCache.new(dir)
      cache.available_bytes = Cache::RESERVE + 10

      cache.emit(native, 'first', output)
      cache.publish
      first = Dir["#{dir}/*.o"].fetch(0)
      cache = TestCache.new(dir)
      cache.emit(native, 'first', output)
      assert_equal 1, native.calls
      assert_equal 'first', File.binread(output)
      File.utime(Time.at(1), Time.at(1), first)

      cache.emit(native, 'second', output)
      cache.available_bytes = Cache::RESERVE - 1
      cache.publish
      assert_empty Dir["#{dir}/*.o"]
      assert_equal 'second', File.binread(output)
      assert_equal 2, native.calls
    end
  end

  def test_lru_eviction_and_clear_leave_unrelated_files_alone
    Dir.mktmpdir do |dir|
      native = FakeNative.new
      output = File.join(dir, 'program')
      cache = TestCache.new(dir)
      cache.available_bytes = Cache::RESERVE + 100
      cache.emit(native, 'fresh', output)
      cache.publish
      recent = Dir["#{dir}/*.o"].fetch(0)
      stale = File.join(dir, "#{'a' * 64}.o")
      File.binwrite(stale, 'unused')
      File.utime(Time.at(1), Time.at(1), stale)

      cache = TestCache.new(dir)
      cache.emit(native, 'new', output)
      cache.available_bytes = Cache::RESERVE + 2
      cache.publish
      refute File.exist?(stale)
      assert File.exist?(recent)
      cache.clear
      assert_empty Dir["#{dir}/*.o"]
      assert_equal 'new', File.binread(output)
    end
  end

  def test_linked_program_rechecks_sources_and_missing_candidates
    Dir.mktmpdir do |dir|
      store = TestCache.new(dir)
      store.available_bytes = Cache::RESERVE + 4096
      program = Natalie::Compiler::ProgramCache.new(store, 'a' * 64)
      source = File.join(dir, 'dep.rb')
      earlier = File.join(dir, 'override.rb')
      output = File.join(dir, 'app')
      File.write(source, 'foo')
      File.binwrite(output, "code\x00")
      program.record(source, 'foo')
      program.probes[earlier] = false
      program.publish(
        output,
        { required_c_files: [], required_c_archives: {}, required_c_extensions: {}, required_rust_files: {} },
      )

      File.unlink(output)
      assert program.restore(output)
      assert_equal "code\x00", File.binread(output)
      assert File.executable?(output)
      File.write(earlier, 'override')
      refute program.restore(output)
      File.unlink(earlier)
      File.write(source, 'bar')
      refute program.restore(output)
      store.clear
      assert_empty Dir["#{dir}/*.run"]
    end
  end

  def test_bundle_replay_checks_the_selection_and_keeps_locks_local
    specs = [['rack', '3.2.9', '/rack.gemspec', 'source', ['/rack/lib'], false]]
    log = []
    resolver = Natalie::Compiler::GemResolver.new(resolution_log: log, bundle_cache: { specs: specs })
    assert_equal specs, resolver.resolve_bundle

    same = Natalie::Compiler::GemResolver.new(bundle_cache: { specs: specs })
    assert same.replay(JSON.parse(JSON.generate(log)))
    changed = [['rack', '3.2.9', '/rack.gemspec', 'source', ['/other/lib'], false]]
    refute Natalie::Compiler::GemResolver.new(bundle_cache: { specs: changed }).replay(log)
    refute Natalie::Compiler::GemResolver.new(bundle_cache: { specs: nil }).replay(log)

    next_version = [['rack', '3.3.0', '/new.gemspec', 'source', ['/new/lib'], false]]
    cache = { specs: next_version }
    candidate = Natalie::Compiler::GemResolver.new(bundle_cache: cache)
    refute candidate.replay(log)
    cache[:specs] = specs
    assert candidate.replay(log)
    cache[:specs] = next_version
    assert_raises(Natalie::Compiler::CompileError) { candidate.resolve_bundle }
  end
end
