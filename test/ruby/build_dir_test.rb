require_relative '../support/compiler_test_helper'

class BuildDirTest < Minitest::Test
  include CompilerTestHelper

  parallelize_me!

  def build(cache, *arguments, env: {}, chdir: ROOT)
    Open3.capture3(env, NAT_BINARY, "--build-dir=#{cache}", '--build-quietly', *arguments, chdir: ROOT)
  end

  def run_ok(cache, *arguments, env: {})
    stdout, stderr, status = build(cache, *arguments, env: env)
    assert status.success?, stderr
    assert_empty stderr
    stdout
  end

  def age_objects(cache)
    paths = Dir[File.join(cache, 'llvm', '**', '*.o')]
    refute_empty paths
    paths.each { |path| File.utime(Time.at(1), Time.at(1), path) }
    paths
  end

  def object_for(cache, source)
    Dir[File.join(cache, 'llvm', '**', "#{Natalie::Compiler::LlvmBackend::Units.id(source)}.o")].fetch(0)
  end

  def test_cached_entrypoint_options_coexist_with_native_dependencies
    Dir.mktmpdir('natalie-llvm-entrypoint-cache') do |dir|
      cache = File.join(dir, 'build')
      extension = File.expand_path('../support/rust_extension/greeter.rs', __dir__)
      code =
        "require '#{extension}'; rust_call!('nat_rust_greeter_greet', 'cache'); " \
          "puts 'cached native entrypoint'; GC.start"
      2.times do |attempt|
        stdout, stderr, status = build(cache, '--profile-app', '--print-objects', '-e', code, chdir: dir)
        assert status.success?, stderr
        assert_match(/Total allocations: \d+/, stdout + stderr)
        path = stdout[/Profile path: (.+)/, 1]
        refute_nil path, stdout
        assert File.size?(path)
        File.unlink(path)
        if attempt.zero?
          objects = age_objects(cache)
          refute_empty Dir[File.join(cache, 'rust_extensions', 'greeter-*.o')]
          assert objects.any? { |object| File.basename(object).start_with?('main-') }
        else
          assert Dir[File.join(cache, 'llvm', '**', '*.o')].all? { |object| File.mtime(object) == Time.at(1) }
        end
      end
      stdout = run_ok(cache, '-e', code)
      assert_equal "cached native entrypoint\n", stdout
    end
  end

  def test_reuses_separate_ruby_objects_and_rebuilds_only_the_changed_file
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'build with spaces')
      main = File.join(dir, 'main.rb')
      first = File.join(dir, 'first.rb')
      second = File.join(dir, 'second.rb')
      File.write(first, "value = 'a'; First = value")
      File.write(second, "Second = 'b'")
      File.write(main, "require #{first.inspect}; require #{second.inspect}; puts First + Second")
      assert_equal "ab\n", run_ok(cache, main)
      objects = age_objects(cache)
      # main.rb, first.rb, second.rb, runtime_eval.rb, and the executable's `main`.
      assert_equal 5, objects.size
      assert_equal "ab\n", run_ok(cache, main)
      assert objects.all? { |path| File.mtime(path) == Time.at(1) }
      File.write(first, "value = 'changed'; extra = 1; First = value")
      assert_equal "changedb\n", run_ok(cache, main)
      refute_equal Time.at(1), File.mtime(object_for(cache, first))
      assert_equal Time.at(1), File.mtime(object_for(cache, second))
      assert_equal Time.at(1), File.mtime(objects.find { |path| File.basename(path) == 'main.o' })
    end
  end

  def test_native_cache_tracks_headers_flags_and_recovers_from_failed_compilation
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'build with spaces')
      extension_dir = File.join(dir, 'native with spaces')
      FileUtils.mkdir_p(extension_dir)
      header = File.join(extension_dir, 'number.h')
      extension = File.join(extension_dir, 'cached_fixture.c')
      bridge = File.join(extension_dir, 'cached_bridge.rs')
      File.write(header, '#define CACHED_NUMBER 11')
      File.write(extension, <<~C)
        #include "number.h"
        #ifndef CACHED_OFFSET
        #define CACHED_OFFSET 0
        #endif
        long long cached_number(void) { return CACHED_NUMBER + CACHED_OFFSET; }
      C
      File.write(bridge, <<~RUST)
        #![no_std]
        extern "C" {
            fn cached_number() -> i64;
        }
        natalie_runtime::rust_call!(nat_test_cached_number, |_, _, _| {
            Ok(natalie_runtime::ext::Value::from_fixnum(unsafe { cached_number() }))
        });
      RUST
      code = <<~RUBY
        require #{extension.inspect}
        require #{bridge.inspect}
        puts rust_call!('nat_test_cached_number')
      RUBY
      assert_equal "11\n", run_ok(cache, '-e', code)
      objects = age_objects(cache)
      native = objects.find { |path| File.basename(path).start_with?('c-cached_fixture-') }
      assert_equal "11\n", run_ok(cache, '-e', code)
      assert objects.all? { |path| File.mtime(path) == Time.at(1) }
      original_time = File.mtime(header)
      File.write(header, '#define CACHED_NUMBER 12')
      File.utime(original_time, original_time, header)
      assert_equal "12\n", run_ok(cache, '-e', code)
      refute_equal Time.at(1), File.mtime(native)
      ruby_object = objects.find { |path| File.basename(path) == 'main.o' }
      assert_equal Time.at(1), File.mtime(ruby_object)
      File.utime(Time.at(1), Time.at(1), native)
      assert_equal "15\n", run_ok(cache, '-e', code, env: { 'NAT_CFLAGS' => '-DCACHED_OFFSET=3' })
      refute_equal Time.at(1), File.mtime(native)
      File.write(header, '#error intentional_cache_failure')
      _, stderr, status = build(cache, '-e', code)
      refute status.success?
      assert_includes stderr, 'intentional_cache_failure'
      File.write(header, '#define CACHED_NUMBER 12')
      assert_equal "12\n", run_ok(cache, '-e', code)
    end
  end

  def test_cached_required_files_preserve_returns_cycles_and_autoload
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'build')
      first = File.join(dir, 'first.rb')
      second = File.join(dir, 'second.rb')
      autoloaded = File.join(dir, 'autoloaded.rb')
      File.write(first, <<~RUBY)
        require #{second.inspect}
        begin
          return
        ensure
          $loaded_ensure = true
        end
      RUBY
      File.write(second, "require #{first.inspect}; $loaded_second = true")
      File.write(autoloaded, 'CachedAutoload = 42')
      code = <<~RUBY
        require #{first.inspect}
        autoload :CachedAutoload, #{autoloaded.inspect}
        p [$loaded_ensure, $loaded_second, CachedAutoload]
      RUBY
      2.times { assert_equal "[true, true, 42]\n", run_ok(cache, '-e', code) }
      script = File.join(dir, 'self_require.rb')
      File.write(script, <<~RUBY)
        $self_require_count = ($self_require_count || 0) + 1
        require #{script.inspect} if $self_require_count == 1
        p $self_require_count
      RUBY
      assert_equal "2\n2\n", run_ok(cache, script)
    end
  end

  def test_native_wrappers_in_required_units_have_stable_names
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'build')
      first = File.join(dir, 'native_first.rb')
      second = File.join(dir, 'native_second.rb')
      main = File.join(dir, 'main.rb')
      File.write(first, <<~RUBY)
        require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
        p rust_call!('nat_test_scale', 2.5, 3)
      RUBY
      File.write(second, <<~RUBY)
        class CachedSecond
          def number = 2
          def self.scaled
            rust_call!('nat_test_scale', 4.0, 2)
          end
        end
      RUBY
      File.write(
        main,
        "require #{first.inspect}; require #{second.inspect}; p [CachedSecond.scaled, CachedSecond.new.number]",
      )
      expected = "7.5\n[8.0, 2]\n"
      assert_equal expected, run_ok(cache, main)
      objects = age_objects(cache)
      File.open(first, 'a') { |file| file.puts "ld_flags! '-L.'" }
      assert_equal expected, run_ok(cache, main)
      assert_equal Time.at(1), File.mtime(object_for(cache, second))
      assert_equal Time.at(1), File.mtime(objects.find { |path| File.basename(path) == 'main.o' })
    end
  end

  def test_shared_library_output_reuses_cached_units_and_loads_into_a_host
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'cache')
      File.write(File.join(dir, 'dependency.rb'), '$cached_shared_value = 42')
      script = 'library.rb'
      File.write(File.join(dir, script), "require_relative 'dependency'; def answer; $cached_shared_value; end")
      library = File.join(dir, 'cache_library.so')
      arguments = ['--compilation-type=shared-object', '-c', library, script]
      command = [NAT_BINARY, '--disable-gems', "--build-dir=#{cache}", *arguments]
      stdout, stderr, status = Open3.capture3(*command, chdir: dir)
      assert status.success?, stderr
      assert_equal ["compiled: library.rb\n", "compiled: dependency.rb\n"], stdout.lines.grep(/^compiled:/)
      objects = age_objects(cache)
      stdout, stderr, status = Open3.capture3({ 'NAT_VERBOSE' => '1' }, *command, chdir: dir)
      assert status.success?, stderr
      assert_equal ["unchanged: library.rb\n", "unchanged: dependency.rb\n"], stdout.lines.grep(/^unchanged:/)
      assert_empty stdout.lines.grep(/^compiled:/)
      assert objects.all? { |path| File.mtime(path) == Time.at(1) }
      names, stderr, status = Open3.capture3('nm', '-g', library)
      assert status.success?, stderr
      symbol =
        names
          .lines
          .map { |line| line.split.last }
          .find { |name| name&.include?('init_') && name.include?('cache_library') }
      refute_nil symbol, names
      symbol = symbol.delete_prefix('_') if RUBY_PLATFORM.include?('darwin')
      loader = <<~RUBY
        require #{File.join(ROOT, 'test/support/library_loader.rb').inspect}
        target = Class.new
        p SharedLibraryLoader.load(#{library.inspect}, #{symbol.inspect}, target)
        p target.new.answer
      RUBY
      assert_equal ":answer\n42\n", run_ok(cache, '-e', loader)
    end
  end

  def test_cached_object_output_links_ruby_and_native_units
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      cache = File.join(dir, 'build')
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, 'CachedObjectValue = 42')
      object = File.join(dir, 'combined.o')
      code = <<~RUBY
        require #{dependency.inspect}
        require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
        p CachedObjectValue
        p rust_call!('nat_test_subtract', 3, 2)
      RUBY
      2.times { assert_equal '', run_ok(cache, '--compilation-type=object', '-c', object, '-e', code) }
      executable = File.join(dir, 'program')
      link_initializer_objects([object], executable)
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "42\n1\n", stdout
    end
  end

  def test_frozen_literals_share_identity_across_relocatable_objects
    Dir.mktmpdir('natalie-frozen-strings') do |dir|
      first = <<~'RUBY'
        # frozen_string_literal: true
        $frozen_literal_id = "separate object\0☃".object_id
      RUBY
      second = <<~'RUBY'
        # frozen_string_literal: true
        GC.start
        literal = "separate object\0☃"
        p literal.frozen?
        p literal.object_id == $frozen_literal_id
      RUBY
      binary = <<~'RUBY'
        # encoding: ASCII-8BIT
        # frozen_string_literal: true
        literal = "separate object\0\xE2\x98\x83"
        p literal.encoding == Encoding::BINARY
        p literal.object_id == $frozen_literal_id
      RUBY
      objects =
        [first, second, binary].each_with_index.map do |source, index|
          path = File.join(dir, "file_#{index}.rb")
          object = File.join(dir, "file_#{index}.o")
          File.write(path, source)
          stdout, stderr, status = run_cli('--disable-gems', '--compilation-type=object', '-c', object, path)
          assert status.success?, stderr
          assert_equal ['', ''], [stdout, stderr]
          object
        end
      executable = File.join(dir, 'program')
      link_initializer_objects(objects, executable)
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "true\ntrue\ntrue\nfalse\n", stdout
    end
  end

  def test_multiple_compilers_can_share_the_build_directory
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      threads = Array.new(3) { Thread.new { build(dir, '-e', 'puts 42') } }
      threads.each do |thread|
        stdout, stderr, status = thread.value
        assert status.success?, stderr
        assert_equal "42\n", stdout
        assert_empty stderr
      end
    end
  end

  def test_multiple_programs_reuse_the_same_required_ruby_object
    Dir.mktmpdir('natalie-llvm-cache') do |dir|
      # Match the compiler's Dir.pwd even when /tmp is a symlink.
      dir = File.realpath(dir)
      cache = File.join(dir, 'build')
      dependency = File.join(dir, 'dependency.rb')
      first = File.join(dir, 'first.rb')
      second = File.join(dir, 'second.rb')
      File.write(dependency, 'SharedValue = 42')
      File.write(first, "require #{dependency.inspect}; p SharedValue")
      File.write(second, "require #{dependency.inspect}; p SharedValue + 1")

      assert_equal "42\n", run_ok(cache, first)
      objects = Dir[File.join(cache, 'llvm_units', '*.o')]
      assert_equal 2, objects.size # dependency.rb and runtime_eval.rb
      objects.each { |path| File.utime(Time.at(1), Time.at(1), path) }

      stdout, stderr, status = Open3.capture3(NAT_BINARY, "--build-dir=#{cache}", second, chdir: dir)
      assert status.success?, stderr
      assert_equal ["compiled: second.rb\n"], stdout.lines.grep(/^compiled:/)
      assert_equal "43\n", stdout.lines.last
      assert_equal objects, Dir[File.join(cache, 'llvm_units', '*.o')]
      objects.each { |path| assert_equal Time.at(1), File.mtime(path) }

      File.write(dependency, 'SharedValue = 51')
      assert_equal "52\n", run_ok(cache, second)
      assert_equal 3, Dir[File.join(cache, 'llvm_units', '*.o')].size
      assert_equal "51\n", run_ok(cache, first)
    end
  end

  def test_multiple_programs_can_share_a_native_constant_object
    Dir.mktmpdir('natalie-llvm-constants-cache') do |dir|
      cache = File.join(dir, 'build')
      File.write(File.join(dir, 'native_constants.rb'), <<~RUBY)
        c_include! '<limits.h>'
        class NativeConstants
          c_constant! 'BITS', 'int', 'CHAR_BIT'
        end
      RUBY
      threads =
        3.times.map do |index|
          path = File.join(dir, "program#{index}.rb")
          File.write(path, "require_relative 'native_constants'; puts NativeConstants::BITS + #{index}")
          Thread.new { build(cache, path) }
        end
      threads.each_with_index do |thread, index|
        stdout, stderr, status = thread.value
        assert status.success?, stderr
        assert_equal "#{8 + index}\n", stdout
        assert_empty stderr
      end
      assert_equal 1, Dir[File.join(cache, 'c_constants', 'constants-*.o')].size
    end
  end
end
