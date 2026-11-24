require_relative '../support/runtime_test_helper'

class RuntimeConstantsTest < Minitest::Test
  include RuntimeTestHelper

  def test_native_autoload_callback_retries_after_a_ruby_exception
    assert_program(<<~RUBY, "native autoload retry\n[\"native-fixture\", 1]\n[42, nil, 2]\n")
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      module NativeAutoloadTarget
        __bind_static_method__ :register, :LlvmFixture_register_native_autoload
      end

      $native_autoload_attempts = 0
      NativeAutoloadTarget.register
      GC.start
      begin
        NativeAutoloadTarget.const_get(:NativeAnswer)
      rescue RuntimeError => error
        puts error.message
      end
      p [NativeAutoloadTarget.autoload?(:NativeAnswer), $native_autoload_attempts]
      GC.start
      p [NativeAutoloadTarget.const_get(:NativeAnswer), NativeAutoloadTarget.autoload?(:NativeAnswer), $native_autoload_attempts]
    RUBY
  end

  def test_registering_and_querying_pending_autoloads
    Dir.mktmpdir('natalie-autoload-registry') do |dir|
      first = File.join(dir, 'first.rb')
      replacement = File.join(dir, 'replacement.rb')
      [first, replacement].each { |path| File.write(path, 'raise "autoload ran"') }

      assert_program(<<~RUBY, "[true, true, nil]\n[true, nil]\n[true, nil]\n")
        module AutoloadRegistry
          autoload :Pending, #{first.inspect}
          autoload :Pending, #{replacement.inspect}
          Existing = nil
          autoload :Existing, #{first.inspect}
        end
        path = AutoloadRegistry.autoload?(:Pending)
        p [path == #{replacement.inspect}, path.frozen?, AutoloadRegistry.autoload?(:Existing)]

        class AutoloadRegistryChild
          include AutoloadRegistry
          Pending = nil
        end
        p [AutoloadRegistryChild.autoload?(:Pending) == path, AutoloadRegistryChild.autoload?(:Pending, false)]

        module FrozenAutoloadRegistry
          Existing = nil
          freeze
          autoload :Existing, #{first.inspect}
          rejected = begin
            autoload :Rejected, #{first.inspect}
            false
          rescue FrozenError => error
            error.receiver.equal?(self)
          end
          p [rejected, autoload?(:Rejected)]
        end
      RUBY
    end
  end

  def test_const_defined_loads_intermediate_autoloads_but_not_the_final_entry
    Dir.mktmpdir('natalie-constant-defined') do |dir|
      intermediate = File.join(dir, 'intermediate.rb')
      final = File.join(dir, 'final.rb')
      File.write(final, 'raise "final autoload ran"')
      File.write(intermediate, <<~RUBY)
        $constant_defined_intermediate_loaded = true
        module ConstantDefinedAutoload::Intermediate
          autoload :Pending, #{final.inspect}
          def self.const_missing(name)
            raise "unexpected const_missing"
          end
        end
      RUBY

      assert_program(<<~RUBY, "[true, false]\n[true, true]\nfalse\n")
        $constant_defined_intermediate_loaded = false
        module ConstantDefinedAutoload
          autoload :Intermediate, #{intermediate.inspect}
        end
        p [ConstantDefinedAutoload.const_defined?(:Intermediate), $constant_defined_intermediate_loaded]
        p [ConstantDefinedAutoload.const_defined?('Intermediate::Pending'), $constant_defined_intermediate_loaded]
        p ConstantDefinedAutoload.const_defined?('Intermediate::Missing')
      RUBY
    end
  end

  def test_removing_a_pending_autoload_does_not_run_its_file
    Dir.mktmpdir('natalie-remove-autoload') do |dir|
      path = File.join(dir, 'pending.rb')
      File.write(path, 'raise "autoload ran"')
      assert_program(<<~RUBY, "true\nnil\nfalse\n")
        module RemovableAutoload
          autoload :Pending, #{path.inspect}
        end
        p RemovableAutoload.const_defined?(:Pending, false)
        p RemovableAutoload.send(:remove_const, :Pending)
        p RemovableAutoload.const_defined?(:Pending, false)
      RUBY
    end
  end

  def test_type_declarations_reopen_autoloaded_types_and_propagate_load_exits
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      klass = File.join(dir, 'class.rb')
      mod = File.join(dir, 'module.rb')
      interrupted = File.join(dir, 'interrupted.rb')
      File.write(klass, <<~RUBY)
        class LazyDefinitions::LoadedClass < DefinitionParent
          def from_file
            :class
          end
        end
      RUBY
      File.write(mod, <<~RUBY)
        module LazyDefinitions::LoadedModule
          def self.from_file
            :module
          end
        end
      RUBY
      File.write(interrupted, 'throw :definition_exit, :from_autoload')
      assert_program(<<~RUBY, "[:class, :module, true]\n:from_autoload\ntrue\n")
        class DefinitionParent; end
        module LazyDefinitions
          autoload :LoadedClass, #{klass.inspect}
          autoload :LoadedModule, #{mod.inspect}
          autoload :Interrupted, #{interrupted.inspect}
        end
        class LazyDefinitions::LoadedClass < DefinitionParent
          def self.reopened?
            true
          end
        end
        module LazyDefinitions::LoadedModule
          GC.start
        end
        p [LazyDefinitions::LoadedClass.new.from_file, LazyDefinitions::LoadedModule.from_file,
           LazyDefinitions::LoadedClass.reopened?]

        p catch(:definition_exit) {
          class LazyDefinitions::Interrupted
            raise 'unexpected class body'
          end
        }
        p LazyDefinitions.autoload?(:Interrupted) == #{interrupted.inspect}
      RUBY
    end
  end

  def test_failed_require_can_retry_after_checked_throw_and_exception
    Dir.mktmpdir('natalie-llvm-require') do |dir|
      file = File.join(dir, 'retry.rb')
      File.write(file, <<~'RUBY')
        $require_attempts = ($require_attempts || 0) + 1
        begin
          throw :failed, :thrown if $require_attempts == 1
          raise $require_error if $require_attempts == 2
          return
        ensure
          puts :cleanup
        end
      RUBY
      assert_program(<<~RUBY, "cleanup\n:thrown\nfalse\ncleanup\ntrue\nfalse\ncleanup\ntrue\nfalse\ntrue\n")
        $require_error = RuntimeError.new('require failed')
        p catch(:failed) { require #{file.inspect} }
        p $LOADED_FEATURES.include?(#{file.inspect})
        begin
          require #{file.inspect}
        rescue RuntimeError => error
          p error.equal?($require_error)
        end
        p $LOADED_FEATURES.include?(#{file.inspect})
        p require(#{file.inspect})
        p require(#{file.inspect})
        p $LOADED_FEATURES.include?(#{file.inspect})
      RUBY
    end
  end

  def test_const_get_keeps_its_path_and_returns_checked_callback_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      root = Module.new
      nested = Module.new
      nested.const_set(:Answer, :found)
      path = String.new('Unknown::Answer')
      root.define_singleton_method(:const_missing) do |name|
        path.replace('Replaced')
        GC.start
        nested
      end
      p [root.const_get(path), path]

      root.const_set(:Nested, nested)
      def nested.const_missing(name)
        throw :lookup, name
      end
      p catch(:lookup) {
        [:checked, DispatchProbe.checked_throw(root, :const_get, 'Nested::Missing')]
      }

      name = Object.new
      def name.to_str
        throw :lookup, :coercion
      end
      p catch(:lookup) { [:checked, DispatchProbe.checked_throw(root, :const_get, name)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:found, "Replaced"]
      [:checked, :Missing]
      [:checked, :coercion]
    OUTPUT
  end

  def test_autoload_registration_survives_gc_and_is_deferred
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'lazy.rb')
      File.write(file, '$autoload_runs = ($autoload_runs || 0) + 1; module LazySpace; Answer = 42; end')
      assert_program(<<~RUBY, "nil\ntrue\n42\n42\n1\nnil\n")
        module LazySpace; end
        def register
          LazySpace.module_eval { autoload :Answer, #{file.inspect} }
        end
        register
        5.times { GC.start }
        p $autoload_runs
        p LazySpace.autoload?(:Answer) == #{file.inspect}
        p LazySpace::Answer
        p LazySpace::Answer
        p $autoload_runs
        p LazySpace.autoload?(:Answer)
      RUBY
    end
  end

  def test_autoload_restores_a_registration_after_a_failed_provisional_value
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'retry.rb')
      File.write(file, <<~RUBY)
        $autoload_runs += 1
        module LazyRetry
          Answer = 42
        end
        raise $autoload_error if $autoload_runs == 1
      RUBY
      assert_program(<<~RUBY, "true\ntrue\n42\n2\nnil\n")
        $autoload_runs = 0
        $autoload_error = RuntimeError.new('retry this autoload')
        module LazyRetry
          autoload :Answer, #{file.inspect}
        end
        begin
          LazyRetry::Answer
        rescue RuntimeError => error
          p error.equal?($autoload_error)
        end
        GC.start
        p LazyRetry.autoload?(:Answer) == #{file.inspect}
        p LazyRetry::Answer
        p $autoload_runs
        p LazyRetry.autoload?(:Answer)
      RUBY
    end
  end

  def test_autoload_preserves_a_replacement_registration_after_a_checked_throw
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      original = File.join(dir, 'original.rb')
      replacement = File.join(dir, 'replacement.rb')
      File.write(original, <<~RUBY)
        $autoload_attempts << :original
        module LazySwitch
          autoload :Answer, #{replacement.inspect}
        end
        GC.start
        throw :autoload_exit, :original_exit
      RUBY
      File.write(replacement, '$autoload_attempts << :replacement; module LazySwitch; Answer = 42; end')
      code = <<~RUBY
        require 'natalie/inline'
        require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
        class DispatchProbe
          __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
        end

        $autoload_attempts = []
        module LazySwitch
          autoload :Answer, #{original.inspect}
        end
        p catch(:autoload_exit) {
          [:checked, DispatchProbe.checked_throw(LazySwitch, :const_get, :Answer)]
        }
        p LazySwitch.autoload?(:Answer) == #{replacement.inspect}
        p LazySwitch::Answer
        p $autoload_attempts
      RUBY
      assert_program(code, <<~OUTPUT)
        [:checked, :original_exit]
        true
        42
        [:original, :replacement]
      OUTPUT
    end
  end

  def test_autoload_shares_require_state_and_preserves_caller_locals
    Dir.mktmpdir('natalie-llvm-autoload') do |dir|
      file = File.join(dir, 'shared.rb')
      File.write(
        file,
        '$autoload_runs = ($autoload_runs || 0) + 1; local = :loaded; LazyFirst = 1; LazySecond = 2; return',
      )
      assert_program(<<~RUBY, "[2, 1]\nfalse\n1\n:caller\n")
        local = :caller
        autoload :LazyFirst, #{file.inspect}
        autoload :LazySecond, #{file.inspect}
        p [LazySecond, LazyFirst]
        p require(#{file.inspect})
        p $autoload_runs
        p local
      RUBY
    end
  end
end
