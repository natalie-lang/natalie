require_relative '../support/compiler_test_helper'

class CompilerTest < Minitest::Test
  include CompilerTestHelper

  parallelize_me!

  def test_linker_preserves_repeated_libraries_and_silences_darwin_warning
    Dir.mktmpdir do |dir|
      stdout, stderr, status = run_cli('-d', 'cc-cmd', '-c', File.join(dir, 'app'), '-e', "ld_flags! '-lz -lz'")
      assert status.success?, stderr
      assert_equal 2, stdout.split.count { |flag| flag.end_with?('/zlib/libz.a') }
      assert_equal RUBY_PLATFORM.include?('darwin'), stdout.include?('-Wl,-no_warn_duplicate_libraries')
      refute_includes stderr, 'ignoring duplicate libraries'
    end
  end

  def test_linux_executable_linkage
    skip unless RUBY_PLATFORM.include?('linux')

    Dir.mktmpdir do |dir|
      executable = File.join(dir, 'program')
      [%w[-c], %w[--compile], %w[--static -c], %w[--static --compile]].each do |options|
        _, stderr, status = run_cli(*options, executable, '-e', 'puts 42')
        assert status.success?, stderr
        headers, stderr, status = Open3.capture3('readelf', '-l', '-d', executable)
        assert status.success?, stderr
        dynamic = !options.include?('--static')
        assert_equal dynamic, headers.include?('INTERP')
        assert_equal dynamic, headers.include?('(NEEDED)')
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "42\n", stdout
      end
    end
  end

  def test_macos_rejects_fully_static_linking
    skip unless RUBY_PLATFORM.include?('darwin')

    _, stderr, status = run_cli('--static', '-c', 'unused', '-e', 'nil')
    refute status.success?
    assert_includes stderr, '--static is only supported on Linux'
  end

  def test_static_nolibc_embeds_native_dependencies
    skip unless RUBY_PLATFORM.match?(/linux|darwin/)

    macos = RUBY_PLATFORM.include?('darwin')
    inspect_command = macos ? %w[otool -L] : %w[readelf -d]

    Dir.mktmpdir do |dir|
      executable = File.join(dir, 'program')
      code = 'require "ffi"; p FFI::MemoryPointer.new(:char, 1, true).read_string(1).bytes'
      [[], ['--static-nolibc']].each do |flags|
        _, stderr, status = run_cli('--compile', executable, *flags, '-e', code)
        assert status.success?, stderr
        headers, stderr, status = Open3.capture3(*inspect_command, executable)
        assert status.success?, stderr
        assert_includes headers, macos ? '/usr/lib/libSystem.' : '[libc.so.6]'
        assert_equal flags.empty?, headers.include?(macos ? '/libffi.' : '[libffi.so')
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "[0]\n", stdout
      end
    end
  end

  def test_static_flags_are_mutually_exclusive
    _, stderr, status = run_cli('--static', '--static-nolibc', '-c', 'unused', '-e', 'nil')
    refute status.success?
    assert_includes stderr, '--static and --static-nolibc are mutually exclusive'
  end

  def test_static_requires_executable_output
    skip unless RUBY_PLATFORM.include?('linux')

    [[], %w[--compilation-type=object -c unused.o], %w[--compilation-type=shared-object -c unused.so]].each do |args|
      _, stderr, status = run_cli('--static', *args, '-e', 'puts 42')
      refute status.success?
      assert_includes stderr, '--static requires -c or --compile with executable output'
    end
  end

  def test_compiler_exits_before_the_application_runs
    code = <<~'RUBY'
      define_macro! 'compiler_pid!' do |call|
        call.expand_ruby(Process.ppid.to_s)
      end
      begin
        Process.kill(0, compiler_pid!)
        abort 'compiler still running'
      rescue Errno::ESRCH
        puts :reaped
      end
    RUBY
    stdout, stderr, status = run_cli('--no-cache', '-e', code)
    assert status.success?, stderr
    assert_equal "reaped\n", stdout
  end

  def test_code_macro_compiles_erb_for_runtime_bindings_in_a_standalone_executable
    code = <<~'RUBY'
      require 'natalie/erb_macro'

      def context_for(x)
        _erbout = :caller
        binding
      end

      template = erb!('<%= x + 1 %>')
      x = 100
      context = context_for(ARGV.fetch(0).to_i)
      puts template.result(context)
      puts template.result(context_for(41))
      p context.local_variable_get(:_erbout)
    RUBY

    Dir.mktmpdir('natalie-compiled-erb') do |dir|
      executable = File.join(dir, 'template')
      _, stderr, status = run_cli('-c', executable, '-e', code)
      assert status.success?, stderr
      assert_empty stderr

      env = { 'NAT_LLVM_LIBRARY' => File.join(dir, 'missing-llvm'), 'NAT_EVAL_DIRECTORY' => nil }
      stdout, stderr, status = Open3.capture3(env, executable, '8')
      assert status.success?, stderr
      assert_equal "9\n42\n:caller\n", stdout
      assert_empty stderr
    end
  end

  def test_yaml_round_trips_in_a_standalone_executable
    code = <<~'RUBY'
      require 'yaml'
      p YAML.safe_load(YAML.dump({ 'data' => [1, true] }))
      p YAML.load_file(ARGV.fetch(0))
    RUBY

    Dir.mktmpdir('natalie-compiled-yaml') do |dir|
      executable = File.join(dir, 'yaml')
      input = File.join(dir, 'input.yaml')
      File.binwrite(input, "\xFF\xFE".b + "---\nname: Natalie\n".encode('UTF-16LE').b)
      _, stderr, status = run_cli('--disable-gems', '--build-quietly', '-c', executable, '-e', code)
      assert status.success?, stderr

      env = { 'NAT_LLVM_LIBRARY' => File.join(dir, 'missing-llvm'), 'NAT_EVAL_DIRECTORY' => nil }
      stdout, stderr, status = Open3.capture3(env, executable, input, chdir: dir)
      assert status.success?, stderr
      assert_equal %({"data" => [1, true]}\n{"name" => "Natalie"}\n), stdout
      assert_empty stderr
    end
  end

  def test_code_macro_reports_nonliteral_arguments_at_the_call_site
    code = <<~'RUBY'
      define_macro! 'echo!' do |call|
        call.expand_ruby(call.literal_string(0).dump)
      end
      text = 'hello'
      echo!(text)
    RUBY
    _, stderr, status = run_cli('--emit-llvm', '-e', code)
    refute status.success?
    assert_includes stderr, '-e:5: echo!: ArgumentError: argument 0 must be a string literal'
  end

  def test_erb_macro_compiles_file_contents_relative_to_the_call_site
    Dir.mktmpdir('natalie-compiled-erb-file') do |dir|
      script = File.join(dir, 'app.rb')
      template = File.join(dir, 'page.erb')
      File.write(script, <<~'RUBY')
        require 'natalie/erb_macro'
        title = ARGV.fetch(0)
        puts erb_file!('page.erb')
      RUBY

      outputs =
        ['<h1><%= title %></h1>', '<title><%= title %></title>'].map do |contents|
          File.write(template, contents)
          executable = File.join(dir, 'app')
          cache = File.join(dir, 'build')
          _, stderr, status = run_cli("--build-dir=#{cache}", '--build-quietly', '-c', executable, script)
          assert status.success?, stderr
          File.unlink(template)
          stdout, stderr, status = Open3.capture3(executable, 'Natalie')
          assert status.success?, stderr
          stdout
        end
      assert_equal ["<h1>Natalie</h1>\n", "<title>Natalie</title>\n"], outputs
    end
  end

  def test_erb_file_renders_with_the_callers_binding_without_the_template_at_runtime
    Dir.mktmpdir('natalie-erb-file') do |dir|
      script = File.join(dir, 'app.rb')
      template = File.join(dir, 'greeting.erb')
      executable = File.join(dir, 'app')
      File.write(template, '<%= @greeting %>, <%= name %>!')
      File.write(script, <<~'RUBY')
        require 'natalie/erb_macro'

        def render(name)
          erb_file! 'greeting.erb'
        end

        @greeting = 'Hello'
        ARGV.each { |name| puts render(name) }
      RUBY
      _, stderr, status = run_cli('-c', executable, script)
      assert status.success?, stderr
      File.unlink(template)
      stdout, stderr, status = Open3.capture3(executable, 'Ada', 'Grace')
      assert status.success?, stderr
      assert_equal "Hello, Ada!\nHello, Grace!\n", stdout
    end
  end

  def test_code_macros_are_imported_by_each_file_that_requires_their_definition
    Dir.mktmpdir('natalie-macro-imports') do |dir|
      File.write(File.join(dir, 'macros.rb'), <<~'RUBY')
        define_macro! 'greeting!' do |call|
          call.expand_ruby("#{call.literal_string(0).dump} + name")
        end
      RUBY
      File.write(File.join(dir, 'consumer.rb'), <<~'RUBY')
        require_relative 'macros'
        name = 'Ada'
        puts greeting!('Hi, ')
      RUBY
      File.write(File.join(dir, 'unrelated.rb'), <<~'RUBY')
        def greeting! = 'ordinary Ruby method'
        puts greeting!
      RUBY
      File.write(File.join(dir, 'main.rb'), <<~'RUBY')
        require_relative 'consumer'
        p require './macros'
        require_relative 'unrelated'
        name = 'Tim'
        puts greeting!('Hello, ')
      RUBY

      stdout, stderr, status = run_cli('main.rb', chdir: dir)
      assert status.success?, stderr
      assert_equal "Hi, Ada\nfalse\nordinary Ruby method\nHello, Tim\n", stdout
      assert_empty stderr
    end
  end

  def test_cli_and_compiler_api_use_llvm
    parser = Natalie::Parser.new('42', '-e')
    compiler = Natalie::Compiler.new(ast: parser.ast, path: '-e')
    assert_instance_of Natalie::Compiler::LlvmBackend, compiler.backend
    stdout, stderr, status = run_cli('-d', 'code', '-e', '42')
    assert status.success?, stderr
    assert_includes stdout, 'define i32 @nat_llvm_eval'
    refute_includes stdout, '#include'
  end

  def test_integer_literals_use_immediates_within_the_fixnum_range
    code = 'p [-4611686018427387905, -4611686018427387904, -1, 0, 1, 4611686018427387903, 4611686018427387904]'
    stdout, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_equal 2, stdout.scan(/call i64 @nat_llvm_integer\(/).size
    assert_program(
      code,
      "[-4611686018427387905, -4611686018427387904, -1, 0, 1, 4611686018427387903, 4611686018427387904]\n",
    )
  end

  def test_guarded_integer_operations_promote_and_fall_back
    code = <<~'RUBY'
      def calculate(a, b)
        [a + b, a - b, a * b, a % b, a < b, a >= b, a == b, a != b, a & b, a | b, a ^ b]
      end
      calculate(6, 7)
      p calculate(-7, 3)
      p calculate(7, -3)
      max = (1 << 62) - 1
      p [max + 1, (-max - 1) - 1, max * 2, 1 + 0.5, 'a' + 'b']
      begin
        calculate(1, 0)
      rescue ZeroDivisionError
        p :zero
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [-4, -10, -21, 2, true, false, false, true, 1, -5, -6]
      [4, 10, -21, -2, false, true, false, true, 5, -1, -6]
      [4611686018427387904, -4611686018427387905, 9223372036854775806, 1.5, "ab"]
      :zero
    OUTPUT
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'load atomic i32, ptr @nat_llvm_integer_operators'
    assert_includes ir, 'getelementptr i8, ptr %env, i64 56'
    refute_includes ir, 'call i1 @nat_llvm_unrefined'
    assert_includes ir, 'call { i64, i1 } @llvm.smul.with.overflow.i64'
    assert_includes ir, 'call i32 @nat_llvm_send_checked'
  end

  def test_static_sends_share_a_symbol_slot_per_name
    ir, stderr, status = run_cli('--emit-llvm', '-e', 'first; first; second')
    assert status.success?, stderr
    slots = ir.scan(/call i32 @nat_llvm_send_checked_cached.*?ptr (@literal_cache\d+)/).flatten
    assert_equal 3, slots.size
    assert_equal slots[0], slots[1]
    refute_equal slots[0], slots[2]
  end

  def test_source_symbol_slots_keep_full_names_and_read_current_values
    code = <<~'RUBY'
      module Probe
        VALUE = :"café\0tail"
        def self.read
          @value = VALUE
          @value
        end
      end
      p Probe.read.equal?("café\0tail".to_sym)
      Probe.send(:remove_const, :VALUE)
      Probe.const_set(:VALUE, :updated)
      GC.start
      p Probe.read
    RUBY
    assert_program(code, "true\n:updated\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    writes = ir.scan(/store atomic i64 %\w+, ptr (@symbol_slot\d+)/).flatten
    reads = ir.scan(/load atomic i64, ptr (@symbol_slot\d+)/).flatten
    assert_operator reads.size, :>, writes.size
    assert_equal reads.uniq.sort, writes.sort
  end

  def test_uncaptured_locals_do_not_call_environment_accessors
    stdout, stderr, status = run_cli('--emit-llvm', '-e', 'value = 41; value += 1; p value')
    assert status.success?, stderr
    assert_match(/load i64, ptr %local\d+/, stdout)
    assert_match(/store volatile i64 %\w+, ptr %local_root\d+/, stdout)
    refute_match(/call (?:void|i64) @nat_llvm_var_(?:get|set)\(/, stdout)
    assert_includes stdout, 'call void @nat_llvm_build_vars(ptr %env, i64 0)'

    stdout, stderr, status = run_cli('--emit-llvm', '-e', 'value = 1; reader = -> { value }; p reader.call')
    assert status.success?, stderr
    assert_match(/call i64 @nat_llvm_var_get\(/, stdout)
    assert_match(/call void @nat_llvm_var_set\(/, stdout)
    assert_match(/call void @nat_llvm_build_vars\(ptr %env, i64 [1-9]/, stdout)
  end

  def test_release_locals_keep_gc_roots_and_share_callback_updates
    code = <<~RUBY
      def ordinary(argument)
        value = String.new('first')
        pair = [value, value = String.new('second'), GC.start]
        [pair[0], pair[1], value, argument]
      end
      def shared
        value = 1
        reader = -> { value += 1 }
        GC.start
        [reader.call, value]
      end
      def callback_local
        value = :before
        begin
          value = :body
          raise 'failure'
        rescue
          value = :rescue
        ensure
          value = :ensure
        end
        value
      end
      def loop_local
        value = 0
        while value < 3
          value += 1
        end
        value
      end
      def nil_local
        value = 'ignored' if false
        GC.start
        value
      end
      p [ordinary(7), shared, callback_local, loop_local, nil_local]
    RUBY
    Dir.mktmpdir('natalie-release-locals') do |dir|
      executable = File.join(dir, 'program')
      driver = <<~RUBY
        require #{File.join(ROOT, 'lib/natalie').inspect}
        parser = Natalie::Parser.new(#{code.inspect}, '-e')
        compiler = Natalie::Compiler.new(ast: parser.ast, path: '-e', options: { build: 'release' })
        compiler.out_path = #{executable.inspect}
        compiler.compile
      RUBY
      stdout, stderr, status = Open3.capture3('ruby', '-r./lib/natalie/host_gems', '-e', driver, chdir: ROOT)
      assert status.success?, stdout + stderr
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "[[\"first\", \"second\", \"second\", 7], [2, 2], :ensure, 3, nil]\n", stdout
      assert_empty stderr
    end
  end

  def test_release_optimization_preserves_gc_roots_and_ensured_returns
    Dir.mktmpdir('natalie-llvm-release') do |dir|
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, <<~RUBY)
        require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
        class OptimizedNative
          def answer = rust_call!('nat_test_subtract', 50, 8)
        end
      RUBY
      code = <<~RUBY
        require #{dependency.inspect}
        def build_reader
          captured = Array.new(100) { |i| "value-\#{i}" }
          begin
            return -> { [captured.first, captured.last, OptimizedNative.new.answer] }
          ensure
            GC.start
          end
        end
        reader = build_reader
        10.times do
          Array.new(100) { 'garbage' * 100 }
          GC.start
        end
        p reader.call
        begin
          raise 'expected'
        rescue => e
          puts e.message
        ensure
          puts :ensured
        end
      RUBY
      source = File.join(dir, 'program.rb')
      File.write(source, code)
      executable = File.join(dir, 'program')
      [nil, File.join(dir, 'cache')].each do |cache|
        driver = <<~RUBY
          require #{File.join(ROOT, 'lib/natalie').inspect}
          parser = Natalie::Parser.new(File.read(#{source.inspect}), #{source.inspect})
          options = { build: 'release', build_dir: #{cache.inspect}, build_quietly: true }
          compiler = Natalie::Compiler.new(ast: parser.ast, path: #{source.inspect}, options: options)
          compiler.out_path = #{executable.inspect}
          compiler.compile
        RUBY
        stdout, stderr, status = Open3.capture3('ruby', '-r./lib/natalie/host_gems', '-e', driver, chdir: ROOT)
        assert status.success?, stdout + stderr
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "[\"value-0\", \"value-99\", 42]\nexpected\nensured\n", stdout
        assert_empty stderr
      end
    end
  end

  def test_missing_llvm_library_reports_a_compile_error
    stdout, stderr, status = run_cli('-e', 'puts 42', env: { 'NAT_LLVM_LIBRARY' => '/missing/LLVM' })
    assert_equal 1, status.exitstatus
    assert_empty stdout
    assert_includes stderr, 'Cannot load LLVM:'
    assert_includes stderr, 'NAT_LLVM_LIBRARY'
    refute_includes stderr, 'terminate called'
  end

  def test_checked_type_bodies_propagate_throw_through_nested_definitions
    code = <<~'RUBY'
      result = catch(:done) do
        module CheckedScope
          TOKEN = :payload
          begin
            class Nested
              begin
                class << self
                  begin
                    throw :done, TOKEN
                  ensure
                    puts :singleton_cleanup
                  end
                end
              ensure
                puts :class_cleanup
              end
            end
          ensure
            puts :module_cleanup
          end
        end
      end
      p result
      body_value = class CheckedScope::Nested
        :reopened
      end
      p body_value
    RUBY
    assert_program(code, "singleton_cleanup\nclass_cleanup\nmodule_cleanup\n:payload\n:reopened\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_declare_type_checked'
    assert_includes ir, 'call i32 @nat_llvm_with_singleton_checked'
  end

  def test_discovers_llvm_through_llvm_config
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    library = Natalie::Compiler::LlvmBackend::Native.new.send(:library)
    skip 'A library file is needed for llvm-config discovery' unless File.file?(library)
    Dir.mktmpdir('natalie-llvm-config') do |dir|
      File.symlink(
        File.realpath(library),
        File.join(dir, RUBY_PLATFORM.include?('darwin') ? 'libLLVM.dylib' : 'libLLVM.so'),
      )
      config = File.join(dir, 'custom llvm-config')
      File.write(config, <<~SH)
        #!/bin/sh
        case "$1" in
          --version) echo 16.0.0 ;;
          --libdir) printf '%s\n' #{dir.shellescape} ;;
          *) exit 1 ;;
        esac
      SH
      File.chmod(0755, config)
      stdout, stderr, status = run_cli('-e', 'puts 42', env: { 'NAT_LLVM_LIBRARY' => nil, 'LLVM_CONFIG' => config })
      assert status.success?, stderr
      assert_equal "42\n", stdout
      assert_empty stderr
    end
  end

  def test_pkg_config_include_paths_reach_generated_c
    Dir.mktmpdir('natalie-pkg-config') do |dir|
      headers = File.join(dir, 'extra headers')
      Dir.mkdir(headers)
      File.write(File.join(headers, 'pkg_config_probe.h'), "#define PACKAGE_CONSTANT 42\n")
      config = File.join(dir, 'custom pkg-config')
      original = ENV.fetch('PKG_CONFIG', 'pkg-config')
      File.write(config, <<~SH)
        #!/bin/sh
        if [ "$1" = "--cflags" ] && [ "$2" = "libffi" ]; then
          printf '%s ' #{['-I', headers].shelljoin.shellescape}
        fi
        exec #{original.shellescape} "$@"
      SH
      File.chmod(0755, config)
      code = <<~RUBY
        require 'ffi'
        module PkgConfigProbe
          c_include! '<pkg_config_probe.h>'
          c_constant! 'PACKAGE_CONSTANT', 'int', 'PACKAGE_CONSTANT'
        end
        puts PkgConfigProbe::PACKAGE_CONSTANT
      RUBY
      stdout, stderr, status = run_cli('--disable-gems', '-e', code, env: { 'PKG_CONFIG' => config })
      assert status.success?, stderr
      assert_equal "42\n", stdout
      assert_empty stderr
    end
  end

  def test_missing_pkg_config_reports_the_required_library
    code = "require 'ffi'"
    _, stderr, status = run_cli('--disable-gems', '-e', code, env: { 'PKG_CONFIG' => '/missing/pkg-config' })
    refute status.success?
    assert_includes stderr, 'Cannot discover "libffi" with "/missing/pkg-config"'
    assert_includes stderr, 'Searched '
  end

  def test_gc_roots_survive_repeated_collections
    assert_program(
      'a = ["persistent" * 20]; i = 0; while i < 100; temporary = "x" * 1000; GC.start; i = i + 1; end; puts a[0].size; puts temporary.size',
      "200\n1000\n",
    )
  end

  def test_frozen_strings
    stdout, stderr, status = run_cli('--enable-frozen-string-literal', '-e', 'p "hello".frozen?')
    assert status.success?, stderr
    assert_equal "true\n", stdout
  end

  def test_encoded_strings_and_frozen_literal_identity
    assert_program(<<~'RUBY', "true\n[97, 0, 255]\nASCII-8BIT\nASCII-8BIT\n")
      # encoding: ASCII-8BIT
      # frozen_string_literal: true
      def literal; "a\x00\xff"; end
      first = literal
      5.times { GC.start }
      p first.equal?(literal) && literal.equal?("a\x00\xff")
      p literal.bytes
      puts literal.encoding.name
      puts "ascii".encoding.name
    RUBY
    assert_program(<<~'RUBY', "[233]\nISO-8859-1\n")
      # encoding: ISO-8859-1
      value = "\xe9"
      p value.bytes
      puts value.encoding.name
    RUBY
  end

  def test_adjacent_literals_do_not_expand_interpolation_ir
    fragments = '"x" ' * 128
    code = 'puts "head#{1}" ' + fragments + '"#{2}tail"'
    stdout, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_operator stdout.scan(/call i32 @nat_llvm_string_append_checked\(/).length, :<=, 6
    assert_program(code, "head1#{'x' * 128}2tail\n")
  end

  def test_constant_lookup_errors_preserve_class_and_module_locations
    code = <<~RUBY
      module LocationModule
        class LocationClass
          MissingLocationConstant
        end
      end
    RUBY
    _, stderr, status = run_cli('-e', code)
    assert_equal 1, status.exitstatus
    assert_includes stderr, "-e:3:in '<class:LocationClass>'"
    assert_includes stderr, "-e:2:in '<module:LocationModule>'"
    assert_includes stderr, "-e:1:in '<main>'"
  end

  def test_runtime_exception_unwinds_through_llvm_frame
    stdout, stderr, status = run_cli('-e', 'puts "before"; raise "llvm exception"; puts "after"')
    assert_equal 1, status.exitstatus
    assert_equal "before\n", stdout
    assert_includes stderr, 'llvm exception (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_ir_and_object_emission_need_no_c_compiler
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      env = { 'CC' => File.join(dir, 'no-c-compiler') }
      stdout, stderr, status = run_cli('--emit-llvm', '-e', 'puts 40 + 2', env: env)
      assert status.success?, stderr
      assert_includes stdout, 'define i32 @nat_llvm_eval'
      refute_includes stdout, '#include'
      path = File.join(dir, 'program.o')
      ir_path = File.join(dir, 'program.ll')
      File.write(ir_path, stdout)
      emit = <<~RUBY
        require #{File.join(ROOT, 'lib/natalie').inspect}
        require #{File.join(ROOT, 'lib/natalie/compiler/backends/llvm_backend/native').inspect}
        Natalie::Compiler::LlvmBackend::Native.new.emit_object(File.read(#{ir_path.inspect}), #{path.inspect})
      RUBY
      _, stderr, status = Open3.capture3(env, 'ruby', '-r./lib/natalie/host_gems', '-e', emit)
      assert status.success?, stderr
      assert_operator File.size(path), :>, 0
    end
  end

  def test_c_driver_only_links_precompiled_objects
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      driver = File.join(dir, 'link-only')
      File.write(driver, <<~SH)
        #!/bin/sh
        for arg do
          case "$arg" in
            -c|-x|*.c|*.cpp) echo 'unexpected compilation' >&2; exit 99 ;;
          esac
        done
        exec "$NAT_LLVM_REAL_CC" "$@"
      SH
      File.chmod(0o755, driver)
      env = { 'CC' => driver, 'NAT_LLVM_REAL_CC' => ENV.fetch('CC', 'cc') }
      stdout, stderr, status = run_cli('-e', 'puts 42', env: env)
      assert status.success?, stderr
      assert_equal "42\n", stdout
    end
  end

  def test_keep_source_retains_usable_llvm_ir
    stdout, stderr, status = run_cli('--keep-source', '-e', 'puts 42')
    assert status.success?, stderr
    assert_includes stdout, "42\n"
    path = stdout[/source file path is: (.+\.ll)/, 1]
    refute_nil path, stdout
    assert_includes File.read(path), '@nat_llvm_eval('
    Dir.mktmpdir('natalie-retained-ir') do |dir|
      require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
      object = File.join(dir, 'retained.o')
      Natalie::Compiler::LlvmBackend::Native.new.emit_object(File.read(path), object)
      assert File.size?(object)
    end
  ensure
    File.unlink(path) if path && File.file?(path)
  end

  def test_print_objects_keeps_allocations_and_dumps_them_at_exit
    stdout, stderr, status = run_cli('--print-objects', '-e', 'puts "llvm object dump"')
    assert status.success?, stderr
    assert_includes stdout, "llvm object dump\n"
    assert_match(/<StringObject 0x[0-9a-f]+ string="llvm object dump">/, stdout + stderr)
    assert_match(/Total allocations: \d+/, stdout + stderr)
  end

  def test_profile_app_records_runtime_events
    Dir.mktmpdir('natalie-llvm-profile') do |dir|
      stdout, stderr, status = run_cli('--profile-app', '-e', 'puts "llvm profile"; GC.start', chdir: dir)
      assert status.success?, stderr
      assert_includes stdout, "llvm profile\n"
      path = stdout[/Profile path: (.+)/, 1]
      refute_nil path, stdout
      require 'json'
      events = JSON.parse(File.read(path))
      assert events.any? { |event| event['name'].include?('puts') }, events.inspect
      assert events.any? { |event| event['name'] == 'GC_Collect' }, events.inspect
    end
  end

  def compile_shared_library(dir, name, code)
    path = File.join(dir, 'build', "#{name}.#{RbConfig::CONFIG.fetch('SOEXT')}")
    FileUtils.mkdir_p(File.dirname(path))
    _, stderr, status = run_cli('--compilation-type=shared-object', '-c', path, '-e', code)
    assert status.success?, stderr
    symbols, stderr, status = Open3.capture3('nm', '-g', path)
    assert status.success?, stderr
    initializer = Natalie::Compiler::NativeBuild.object_name(path)
    symbol = symbols.lines.map { |line| line.split.last }.find { |name| name&.include?("init_#{initializer}") }
    refute_nil symbol, symbols
    symbol = symbol.delete_prefix('_') if RUBY_PLATFORM.include?('darwin')
    [path, symbol]
  end

  def shared_library_loader
    <<~RUBY
      require #{File.join(ROOT, 'test/support/library_loader.rb').inspect}
    RUBY
  end

  def test_shared_libraries_load_without_symbol_collisions
    Dir.mktmpdir('natalie-shared-test') do |dir|
      first = compile_shared_library(File.join(dir, 'first'), 'library-with-dashes', <<~RUBY)
        def native_answer = 1
        def across(peer)
          peer.receive { return :first }
          :wrong
        end
        def answer
          GC.start
          ['first', native_answer]
        end
      RUBY
      second = compile_shared_library(File.join(dir, 'second'), 'library-with-dashes', <<~RUBY)
        require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
        def native_answer = 9
        def subtract(left, right) = rust_call!('nat_test_subtract', left, right)
        def self.apply(value, &block) = rust_call!('nat_test_apply', value, block)
        def receive
          yield
          :wrong
        end
        def answer
          GC.start
          ['second', native_answer, subtract(20, 3), self.class.apply(6) { |n| n * 7 }]
        end
      RUBY
      code = shared_library_loader + <<~RUBY
        first = Class.new
        second = Class.new
        original_name = $0
        p SharedLibraryLoader.load(#{first[0].inspect}, #{first[1].inspect}, first)
        p SharedLibraryLoader.load(#{second[0].inspect}, #{second[1].inspect}, second)
        p [first.new.answer, second.new.answer, first.new.answer]
        p $0 == original_name
        p first.new.across(second.new)
      RUBY
      stdout, stderr, status = run_cli('-e', code)
      assert status.success?, stderr
      assert_equal ":answer\n:answer\n[[\"first\", 1], [\"second\", 9, 17, 42], [\"first\", 1]]\ntrue\n:first\n", stdout
      assert_empty stderr
    end
  end

  def test_shared_library_returns_and_exceptions_cross_the_c_abi
    Dir.mktmpdir('natalie-shared-test') do |dir|
      plain = compile_shared_library(dir, 'plain', '6 * 7')
      dependency = File.join(dir, 'dependency.rb')
      File.write(dependency, <<~RUBY)
        begin
          $shared_dependency = 7
          return
        ensure
          $shared_dependency += 1
        end
      RUBY
      returning = compile_shared_library(dir, 'returning', <<~RUBY)
        require #{dependency.inspect}
        begin
          return 42
        ensure
          $shared_ensure = true
        end
      RUBY
      raising = compile_shared_library(dir, 'raising', <<~RUBY)
        begin
          raise 'shared failure'
        ensure
          $shared_ensure = :exception
        end
      RUBY
      code = shared_library_loader + <<~RUBY
        p SharedLibraryLoader.load(#{plain[0].inspect}, #{plain[1].inspect}, Module.new)
        p SharedLibraryLoader.load(#{returning[0].inspect}, #{returning[1].inspect}, Module.new)
        p $shared_ensure
        p $shared_dependency
        begin
          SharedLibraryLoader.load(#{raising[0].inspect}, #{raising[1].inspect}, Module.new)
        rescue => e
          p [e.message, $shared_ensure]
        end
      RUBY
      stdout, stderr, status = run_cli('-e', code)
      assert status.success?, stderr
      assert_equal "42\n42\ntrue\n8\n[\"shared failure\", :exception]\n", stdout
      assert_empty stderr
    end
  end

  def test_short_circuit_branches_merge_the_entire_stack
    assert_program(
      'x = nil; p [x || 3, false && 4, 5 && 6]; p(10 + (x || 2)); p(true || false)',
      "[3, false, 6]\n12\ntrue\n",
    )
  end

  def test_real_spec_runner_reports_assertion_failures
    Dir.mktmpdir('natalie-llvm-spec') do |dir|
      file = File.join(dir, 'failure_spec.rb')
      File.write(file, <<~RUBY)
        require #{File.join(ROOT, 'spec/spec_helper').inspect}
        describe 'LLVM runner' do
          it('reports a failed assertion') { nil.should == true }
        end
      RUBY
      stdout, stderr, status = run_cli(file)
      assert_equal 1, status.exitstatus, stderr
      assert_includes stdout, '1 example, 1 expectation, 1 failure, 0 errors'
      assert_empty stderr
    end
  end

  def native_extension_program
    <<~RUBY
      require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
      class NativeFixture
        def subtract(left, right) = rust_call!('nat_test_subtract', left, right)
        def self.apply(value, &block) = rust_call!('nat_test_apply', value, block)
      end
      p NativeFixture.new.subtract(20, 3)
      p NativeFixture.apply(6) { |n| n * 7 }
      p rust_call!('nat_test_scale', 2.5, 3)
    RUBY
  end

  def test_native_constants_and_allocator_errors
    code = <<~RUBY
      require #{File.join(ROOT, 'test/support/dispatch_probe.rb').inspect}
      c_include! '<limits.h>'
      class NativeConstants
        c_constant! 'BITS', 'int', 'CHAR_BIT'
      end
      p NativeConstants::BITS

      [Proc, Enumerator::ArithmeticSequence, Symbol, Class.new.singleton_class].each do |klass|
        error = DispatchProbe.checked_exception(klass, :allocate)
        p [error.class, error.message]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      8
      [TypeError, "allocator undefined for Proc"]
      [TypeError, "allocator undefined for Enumerator::ArithmeticSequence"]
      [TypeError, "allocator undefined for Symbol"]
      [TypeError, "can't create instance of singleton class"]
    OUTPUT
  end

  def test_native_exception_unwinds_through_llvm
    code = <<~RUBY
      require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
      class NativeFailure
        def self.fail = rust_call!('nat_test_fail')
      end
      NativeFailure.fail
    RUBY
    _, stderr, status = run_cli('-e', code)
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'native extension failure (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_native_extension_in_required_ruby_file
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'library.rb')
      File.write(file, native_extension_program)
      code = <<~RUBY
        require #{file.inspect}
        def subtract(...) = rust_call!('nat_test_subtract', ...)
        def from_ten(...) = rust_call!('nat_test_subtract', 10, ...)
        p NativeFixture.new.subtract(10, 4)
        p subtract(12, 3)
        p from_ten(7)
      RUBY
      assert_program(code, "17\n42\n7.5\n6\n9\n3\n")
    end
  end

  def test_native_extension_ir_emission_needs_no_c_compiler
    stdout, stderr, status = run_cli('--emit-llvm', '-e', native_extension_program, env: { 'CC' => '/no-c-compiler' })
    assert status.success?, stderr
    assert_includes stdout, 'declare i32 @nat_test_subtract(ptr, i64, ptr, i64, ptr, ptr)'
    refute_includes stdout, '#include'
  end

  def test_multiple_object_initializers_link_with_native_macros_and_shared_ruby_dependencies
    [false, true].each do |cached|
      Dir.mktmpdir('natalie-object-initializers') do |dir|
        dependency = File.join(dir, 'dependency.rb')
        File.write(dependency, '$object_dependency_loads = ($object_dependency_loads || 0) + 1')
        first = File.join(dir, 'first.rb')
        second = File.join(dir, 'second.rb')
        File.write(first, <<~RUBY)
          $object_zero = $0
          require #{dependency.inspect}
          c_include! '<limits.h>'
          class FirstInitializer
            c_constant! 'BITS', 'int', 'CHAR_BIT'
            def answer = BITS * 5
          end
          $object_reader = -> { FirstInitializer.new.answer }
        RUBY
        File.write(second, <<~RUBY)
          require #{dependency.inspect}
          require #{File.join(ROOT, 'test/support/rust_extension/fixture.rs').inspect}
          class SecondInitializer
            def answer = rust_call!('nat_test_subtract', 5, 3)
          end
          GC.start
          p [$object_reader.call, SecondInitializer.new.answer, $object_dependency_loads, $0 == $object_zero]
        RUBY
        objects =
          [first, second].map do |source|
            object = "#{source}.o"
            options = ['--compilation-type=object', '-c', object]
            options += ["--build-dir=#{File.join(dir, 'cache')}", '--build-quietly'] if cached
            _, stderr, status = run_cli(*options, source)
            assert status.success?, stderr
            object
          end
        executable = File.join(dir, 'program')
        link_initializer_objects(objects, executable)
        stdout, stderr, status = Open3.capture3(executable)
        assert status.success?, stderr
        assert_equal "[40, 2, 1, true]\n", stdout
        assert_empty stderr
      end
    end
  end

  def test_object_initializers_preserve_return_values_and_ensure
    Dir.mktmpdir('natalie-object-return') do |dir|
      plain = File.join(dir, 'plain.o')
      returning = File.join(dir, 'returning.o')
      # Separate source files: objects that share a source name (like two
      # `-e` programs) share debug map entries, and dsymutil warns.
      [[plain, '40 + 2'], [returning, 'begin; return 43; ensure; puts :ensured; end']].each do |object, code|
        source = object.sub(/\.o\z/, '.rb')
        File.write(source, code)
        _, stderr, status = run_cli('--compilation-type=object', '-c', object, source)
        assert status.success?, stderr
      end
      executable = File.join(dir, 'program')
      link_initializer_objects([plain, returning], executable, print_results: true)
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "42\nensured\n43\n", stdout
      assert_empty stderr
    end
  end

  def test_native_extension_executable_and_combined_object
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      executable = File.join(dir, 'program')
      object = File.join(dir, 'program.o')
      _, stderr, status = run_cli('-c', executable, '-e', native_extension_program)
      assert status.success?, stderr
      stdout, stderr, status = Open3.capture3(executable)
      assert status.success?, stderr
      assert_equal "17\n42\n7.5\n", stdout
      _, stderr, status = run_cli('--compilation-type=object', '-c', object, '-e', native_extension_program)
      assert status.success?, stderr
      linked = File.join(dir, 'from-object')
      link_initializer_objects([object], linked)
      stdout, stderr, status = Open3.capture3(linked)
      assert status.success?, stderr
      assert_equal "17\n42\n7.5\n", stdout
    end
  end

  def test_anonymous_arguments_and_blocks_survive_closure_capture
    assert_program(
      'def capture(*); proc { GC.start; [*] }; end; p capture(1,2).call; def relay(&); [1,2].map(&); end; p relay { |x| x * 3 }',
      "[1, 2]\n[3, 6]\n",
    )
  end

  def test_binary_regexp_literals
    assert_program(<<~'RUBY', "ASCII-8BIT\ntrue\nnil\nUTF-8\n[195, 169]\n")
      # encoding: binary
      pattern = /\xAA/
      puts pattern.encoding.name
      p pattern.match?("\xAA")
      p pattern.match("\nA")
      puts /./u.encoding.name
      p /./u.match("\u{e9}")[0].bytes
    RUBY
  end

  def test_case_matching_keeps_other_expression_operands
    assert_program(
      'p [7, case 2; when 1; 10; when 2; 20; else; 30; end, 8]; a,b = [4,5]; p [a,b]',
      "[7, 20, 8]\n[4, 5]\n",
    )
  end

  def test_rescue_results_and_nested_exception_state
    assert_program(
      'p [10, (begin; raise "outer"; rescue => e; p $!.message; begin; raise "inner"; rescue; p $!.message; end; p $!.message; 20; end), 30]; p $!',
      "\"outer\"\n\"inner\"\n\"outer\"\n[10, 20, 30]\nnil\n",
    )
  end

  def test_rescue_matcher_propagates_checked_exits
    code = <<~'RUBY'
      reject = Class.new
      def reject.===(error)
        GC.start
        p [:reject, error.message]
        false
      end
      stop = Class.new
      def stop.===(error)
        GC.start
        throw :finished, error
      end
      after = Class.new
      def after.===(_)
        raise 'matcher should not run'
      end

      original = RuntimeError.new('original')
      returned = catch(:finished) do
        begin
          raise original
        rescue reject, stop, after
          raise 'handler should not run'
        ensure
          puts 'ensure'
        end
      end
      p [returned.equal?(original), $!.nil?]
    RUBY
    assert_program(code, "[:reject, \"original\"]\nensure\n[true, true]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_match_exception_checked'
  end

  def test_ensure_runs_for_returns_and_block_breaks
    assert_program(
      'def f; begin; return 2; ensure; puts :method; end; end; p f; p(1.times { begin; break 4; ensure; puts :block; end }); def g; [1].each { return 8 }; 9; end; p g',
      "method\n2\nblock\n4\n8\n",
    )
  end

  def test_ensure_regions_return_checked_send_exits_through_rust_callbacks
    code = <<~'RUBY'
      def invoke(log)
        begin
          :receiver.tap do |value|
            begin
              raise "from #{value}"
            ensure
              GC.start
              log << [:block, $!.message]
            end
          end
        ensure
          log << [:method, $!.message]
        end
      end

      log = []
      begin
        invoke(log)
      rescue RuntimeError => error
        p [error.message, log]
      end
    RUBY
    assert_program(code, "[\"from receiver\", [[:block, \"from receiver\"], [:method, \"from receiver\"]]]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_send_checked'
    assert_includes ir, 'call i32 @nat_llvm_ensure_checked'
    assert_includes ir, 'call i64 @nat_llvm_block_checked'
    assert_match(/ret i32 %/, ir)
  end

  def test_checked_methods_preserve_returns_from_aliased_block_methods
    code = <<~RUBY
      def install(klass)
        klass.define_method(:converted) do |value|
          return value if value == :early
          :normal
        end
        klass.alias_method(:renamed, :converted)
        klass.class_eval { alias keyword_renamed converted }
      end

      klass = Class.new
      install(klass)
      receiver = klass.new
      p [receiver.converted(:early), receiver.renamed(:early), receiver.renamed(:other),
         receiver.keyword_renamed(:early)]
    RUBY
    assert_program(code, "[:early, :early, :normal, :early]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_install_method_checked'
    assert_includes ir, 'call i32 @nat_llvm_alias_checked'
    assert_match(/define internal i32 @fn\w*\(ptr %env, i64 %self, ptr %args, ptr %block, ptr %outcome\)/, ir)
  end

  def test_checked_calls_preserve_exits_through_forwarding_super_and_splatted_yield
    code = <<~RUBY
      class CheckedParent
        def run(values, splatted)
          if splatted
            yield(*values)
          else
            yield values.first
          end
        ensure
          puts :yield_cleanup
        end
      end

      class CheckedChild < CheckedParent
        def run(...)
          super
        ensure
          puts :super_cleanup
        end
      end

      def forward(...)
        CheckedChild.new.run(...)
      ensure
        puts :forward_cleanup
      end

      p catch(:done) { forward([:pending], true) { |value| throw :done, value } }
      p forward([:normal], false) { |value| value }
    RUBY
    assert_program(
      code,
      "yield_cleanup\nsuper_cleanup\nforward_cleanup\n:pending\nyield_cleanup\nsuper_cleanup\nforward_cleanup\n:normal\n",
    )
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    %w[send_dynamic super yield_array yield].each do |operation|
      assert_includes ir, "call i32 @nat_llvm_#{operation}_checked"
    end
  end

  def test_hash_splat_propagates_a_checked_conversion_exit
    code = <<~'RUBY'
      payload = Object.new
      source = Object.new
      source.define_singleton_method(:to_hash) { throw :target, payload }
      result = catch(:target) do
        begin
          { first: 1, **source }
        ensure
          GC.start
          puts :cleanup
        end
      end
      p result.equal?(payload)
    RUBY
    assert_program(code, "cleanup\ntrue\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_hash_merge_checked'
  end

  def test_lambda_return_and_block_next_run_ensure
    assert_program(
      'f = -> { begin; return 9; ensure; p :lambda; end }; p f.call; p [1,2].map { |x| begin; next x+10; ensure; p x; end }',
      ":lambda\n9\n1\n2\n[11, 12]\n",
    )
  end

  def test_return_from_rescue_and_exception_from_ensure
    assert_program(
      'def f; begin; raise "bad"; rescue; return 7; end; end; p f; begin; begin; raise "first"; ensure; raise "second"; end; rescue => e; p e.message; end; p $!',
      "7\n\"second\"\nnil\n",
    )
  end

  def test_exception_regions_share_locals_and_gc_roots
    assert_program(
      'x = "persistent"; begin; x = [x * 10]; raise "bad"; rescue; GC.start; p x[0].size; x = 4; ensure; p x; end; p x',
      "100\n4\n4\n",
    )
  end

  def test_keyword_validation_uses_runtime_diagnostics
    assert_program(
      'def f(a:,b:); end; begin; f; rescue => e; p e.message; end; def g(x,a:); end; begin; g; rescue => e; p e.message; end; def h(a:1); end; begin; h(z:2,y:3); rescue => e; p e.message; end; def none(**nil); :ok; end; p none; begin; none(x:1); rescue => e; p e.message; end',
      "\"missing keywords: :a, :b\"\n\"wrong number of arguments (given 0, expected 1; required keyword: a)\"\n\"unknown keywords: :z, :y\"\n:ok\n\"no keywords accepted\"\n",
    )
  end

  def test_keyword_ir_needs_no_c_compiler
    code = 'def f(a:, b: 2, **rest); [a,b,rest]; end; p f(a:1,x:3)'
    stdout, stderr, status = run_cli('--emit-llvm', '-e', code, env: { 'CC' => '/no-c-compiler' })
    assert status.success?, stderr
    assert_includes stdout, 'nat_llvm_check_keywords'
    refute_includes stdout, 'nat_llvm_init_extensions'
  end

  def test_tempfile_ruby_library_with_native_extension
    assert_program(
      'require "tempfile"; Tempfile.create(["llvm", ".tmp"]) { |f| f.write("real stdlib"); f.rewind; p f.read }',
      "\"real stdlib\"\n",
    )
  end

  def test_native_loop_branches_keep_break_values_local_to_each_iteration
    code = <<~'RUBY'
      rows = []
      i = 0
      while i < 3
        i += 1
        j = 0
        rows << (until j >= 2
          j += 1
          redo if j == 1
          next if i == 2
          break [i, j]
        end)
      end
      p rows
    RUBY
    assert_program(code, "[[1, 2], nil, [3, 2]]\n")
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_loop_checkpoint'
    refute_includes ir, 'call i32 @nat_llvm_loop_step_checked'
    refute_match(/call (?:void|i64) @nat_llvm_var_(?:get|set)\(/, ir)
  end

  def test_loop_jumps_run_ensure_and_return_break_value
    assert_program(
      'i=0; p(while i<5; begin; i+=1; next if i==2; break i if i==4; ensure; p i; end; end)',
      "1\n2\n3\n4\n4\n",
    )
  end

  def test_checked_nested_loops_propagate_throw_through_ensure
    code = <<~'RUBY'
      def run
        while true
          begin
            while true
              begin
                throw :done, :payload
              ensure
                puts :inner
              end
            end
          ensure
            puts :outer
          end
        end
      end

      p catch(:done) { run }
    RUBY
    assert_program(code, "inner\nouter\n:payload\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_loop_step_checked'
  end

  def test_redo_skips_loop_condition_and_runs_block_ensure
    assert_program(
      'i=0; j=0; while (i+=1)<3; j+=1; redo if j<3; end; p [i,j]; values=[]; [1].each { |x| begin; values << x; redo if values.count(x)<2; ensure; values << :ensure; end }; p values',
      "[3, 4]\n[1, :ensure, 1, :ensure]\n",
    )
  end

  def test_retry_restarts_rescue_body_and_restores_exception
    assert_program(
      'n=0; begin; n+=1; raise "again" if n<3; rescue; retry; ensure; puts :ensure; end; p n; p $!',
      "ensure\n3\nnil\n",
    )
  end

  def test_checked_retry_crosses_ensure_and_restarts_only_its_rescue
    code = <<~'RUBY'
      events = []
      attempts = 0
      begin
        attempts += 1
        raise "attempt #{attempts}" if attempts < 3
        events << [:body, $!]
      rescue RuntimeError
        begin
          retry
        ensure
          events << [:retry_cleanup, $!.message]
        end
      ensure
        events << [:final_cleanup, $!]
      end
      p events
    RUBY
    assert_program(
      code,
      "[[:retry_cleanup, \"attempt 1\"], [:retry_cleanup, \"attempt 2\"], [:body, nil], [:final_cleanup, nil]]\n",
    )
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'call i32 @nat_llvm_rescue_checked'
    assert_includes ir, 'call i32 @nat_llvm_jump_checked'
    refute_includes ir, 'call i64 @nat_llvm_try'
  end

  def test_top_level_return_crosses_loop_and_ensure_regions
    assert_program('i=0; begin; while true; i+=1; return if i==2; end; ensure; p i; end; puts :unreachable', "2\n")
    code = 'begin; [1].each { return }; ensure; puts :done; end; puts :unreachable'
    assert_program(code, "done\n")

    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    assert_includes ir, 'define internal i32 @nat_llvm_eval_body'
    assert_includes ir, 'call i32 @nat_llvm_run_entry'
  end

  def test_return_in_required_file_only_exits_that_file
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'early_return.rb')
      File.write(file, 'begin; puts :before; return; ensure; puts :ensured; end; puts :unreachable')
      assert_program("p require(#{file.inspect}); puts :loaded", "before\nensured\ntrue\nloaded\n")
    end
  end

  def test_nonlocal_return_crosses_a_recursive_load
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'recursive_load.rb')
      File.write(file, <<~RUBY)
        if $load_callback
          begin
            $load_callback.call
          ensure
            puts :inner_ensure
          end
        else
          $load_callback = proc { return }
          begin
            load #{file.inspect}
            puts :fell_through
          ensure
            puts :outer_ensure
          end
        end
      RUBY
      code = "load #{file.inspect}; puts :loaded"
      expected = "inner_ensure\nouter_ensure\nloaded\n"
      assert_program(code, expected)

      stdout, stderr, status = run_cli("--build-dir=#{File.join(dir, 'cache')}", '--build-quietly', '-e', code)
      assert status.success?, stderr
      assert_equal expected, stdout
      assert_empty stderr
    end
  end

  def test_defined_probes_preserve_nil_valued_variables_and_do_not_call_methods
    assert_program(
      '$g=nil; @i=nil; p [defined?($g),defined?($missing_g),defined?(@i),defined?(@missing_i),defined?(MissingConstant)]; def f; raise "not called"; end; p defined?(f); p defined?(does_not_exist); p defined?(puts); p defined?(f).frozen?',
      "[\"global-variable\", nil, \"instance-variable\", nil, nil]\n\"method\"\nnil\n\"method\"\ntrue\n",
    )
  end

  def test_instance_variable_instructions_propagate_checked_outcomes
    code = <<~'RUBY'
      class Slot
        def write(value, log)
          @value = value
        ensure
          log << [defined?(@value), @value]
        end
      end

      log = []
      slot = Slot.new
      p slot.write(:stored, log)
      p slot.write(nil, log)
      slot.freeze
      begin
        slot.write(false, log)
      rescue FrozenError => error
        p error.class
      end

      class ThrowingSlot < Slot
        def inspect
          throw :inspect, :from_inspect
        end
      end

      slot = ThrowingSlot.new.freeze
      p catch(:inspect) { slot.write(false, log) }
      p log
    RUBY
    assert_program(code, <<~OUTPUT)
      :stored
      nil
      FrozenError
      :from_inspect
      [["instance-variable", :stored], ["instance-variable", nil], ["instance-variable", nil], [nil, nil]]
    OUTPUT
    ir, stderr, status = run_cli('--emit-llvm', '-e', code)
    assert status.success?, stderr
    %w[get_cached set defined].each do |operation|
      assert_includes ir, "call i32 @nat_llvm_ivar_#{operation}_symbol_checked"
    end
  end

  def test_nested_and_escaping_closures_share_locals
    assert_program(
      'def counter(n); proc { |step| n = n + step; GC.start; n }; end; c = counter(10); p c.call(2); p c.call(3); x = 0; 2.times { 3.times { x = x + 1 } }; p x',
      "12\n15\n6\n",
    )
  end

  def test_wrong_method_arity_and_exception_in_callback
    stdout, stderr, status = run_cli('-e', 'def f(x); x; end; f')
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'wrong number of arguments'
    stdout, stderr, status = run_cli('-e', '1.times { raise "callback error" }')
    assert_equal 1, status.exitstatus
    assert_includes stderr, 'callback error (RuntimeError)'
    refute_includes stderr, 'terminate called'
  end

  def test_require_load_and_separate_file_locals
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      file = File.join(dir, 'required.rb')
      File.write(file, 'x = 99; $loads = ($loads || 0) + 1; def loaded_value; 42; end')
      assert_program(
        "x = 7; p require(#{file.inspect}); p require(#{file.inspect}); p load(#{file.inspect}); p $loads; p loaded_value; p x",
        "true\nfalse\ntrue\n2\n42\n7\n",
      )
    end
  end

  def test_load_accepts_a_path_relative_to_the_source_directory
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, 'payload.rb'), '$loads = ($loads || 0) + 1')
      driver = File.join(dir, 'driver.rb')
      File.write(driver, <<~'RUBY')
        p load(__dir__ + '/payload.rb')
        p load(__dir__ + '/payload.rb')
        p $loads
      RUBY
      stdout, stderr, status = run_cli(driver)
      assert status.success?, stderr
      assert_equal "true\ntrue\n2\n", stdout
    end
  end

  def test_begin_blocks_run_before_the_loaded_file_body
    Dir.mktmpdir do |dir|
      payload = File.join(dir, 'payload.rb')
      File.write(payload, <<~'RUBY')
        p :body
        BEGIN { local = :first }
        BEGIN { local = [local, :second] }
        p local
      RUBY
      stdout, stderr, status = run_cli('-e', "p :main; require #{payload.dump}")
      assert status.success?, stderr
      assert_equal ":main\n:body\n[:first, :second]\n", stdout
    end
  end

  def test_autoload_relative_packages_the_feature_but_defers_execution
    Dir.mktmpdir('natalie-autoload-relative') do |dir|
      driver = File.join(dir, 'main.rb')
      feature = File.join(dir, 'answer.rb')
      executable = File.join(dir, 'main')
      File.write(feature, "puts :loading\nmodule Lazy; Answer = 42; end\n")
      File.write(driver, <<~'RUBY')
        module Lazy
          autoload_relative :Answer, './answer'
        end
        puts Lazy.autoload?(:Answer)
        GC.start
        p Lazy::Answer
        p Lazy::Answer
        p Lazy.autoload?(:Answer)
      RUBY

      _, stderr, status = run_cli('-c', executable, 'main.rb', chdir: dir)
      assert status.success?, stderr
      File.unlink(driver, feature)
      stdout, stderr, status = Open3.capture3(executable, chdir: ROOT)
      assert status.success?, stderr
      assert_equal "#{File.join(File.realpath(dir), 'answer')}\nloading\n42\n42\nnil\n", stdout
    end
  end

  def test_autoload_relative_missing_feature_fails_only_on_lookup
    assert_program(<<~'RUBY', "true\nmissing\ntrue\n")
      autoload_relative :Later, 'absent-feature'
      p Object.const_defined?(:Later, false)
      begin
        Later
      rescue LoadError
        puts :missing
      end
      p autoload?(:Later) == File.expand_path('absent-feature')
    RUBY
  end

  def test_compiled_constant_reads_return_checked_autoload_and_missing_exits
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'exit.rb')
      File.write(file, 'throw :constant_exit, :from_autoload')
      code = <<~RUBY
        module LazyRead
          autoload :Answer, #{file.inspect}

          def self.const_missing(name)
            throw :constant_exit, name
          end
        end
        p catch(:constant_exit) {
          begin
            LazyRead::Answer
          ensure
            GC.start
            puts :cleanup
          end
        }
        p LazyRead.autoload?(:Answer) == #{file.inspect}
        p catch(:constant_exit) { LazyRead::Missing }
      RUBY
      assert_program(code, "cleanup\n:from_autoload\ntrue\n:Missing\n")
      ir, stderr, status = run_cli('--emit-llvm', '-e', code)
      assert status.success?, stderr
      assert_includes ir, 'call i32 @nat_llvm_const_symbol_checked'
    end
  end

  def test_recursive_require
    Dir.mktmpdir('natalie-llvm-test') do |dir|
      a, b = %w[a.rb b.rb].map { |name| File.join(dir, name) }
      File.write(a, "require_relative 'b'; puts 'a'")
      File.write(b, "require_relative 'a'; puts 'b'")
      assert_program("require #{a.inspect}", "b\na\n")
    end
  end

  def test_nonliteral_require_relative_can_fall_back_to_a_literal_require
    Dir.mktmpdir('natalie-relative-load') do |dir|
      feature = File.join(dir, 'fallback.rb')
      File.write(feature, "puts 'fallback loaded'")
      assert_program(<<~RUBY, "fallback loaded\n")
        version = RUBY_VERSION.split('.').first
        begin
          require_relative "\#{version}/extension"
        rescue LoadError
          require #{feature.dump}
        end
      RUBY
    end
  end

  def test_invalid_ir_reports_an_error_without_aborting
    require_relative '../../lib/natalie/compiler/backends/llvm_backend'
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    error =
      assert_raises(Natalie::Compiler::CompileError) do
        Natalie::Compiler::LlvmBackend::Native.new.emit_object('invalid llvm ir', '/unused.o')
      end
    assert_includes error.message, 'expected top-level entity'
  end

  def test_verifier_rejects_invalid_ssa_without_aborting
    require_relative '../../lib/natalie/compiler/backends/llvm_backend/native'
    ir = <<~LLVM
      define i64 @bad() {
      entry:
        br label %other
      other:
        %x = add i64 1, %x
        ret i64 %x
      }
    LLVM
    error =
      assert_raises(Natalie::Compiler::CompileError) do
        Natalie::Compiler::LlvmBackend::Native.new.emit_object(ir, '/unused.o')
      end
    assert_includes error.message, 'Only PHI nodes may reference their own value'
  end

  def test_native_emitter_recovers_from_parser_verifier_and_emission_errors
    stdout, stderr, status = run_cli('test/support/llvm/native_errors.rb')
    assert status.success?, stderr
    assert_equal "LLVM native error recovery passed\n", stdout
    assert_empty stderr
  end
end
