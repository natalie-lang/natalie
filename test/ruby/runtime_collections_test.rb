require_relative '../support/runtime_test_helper'

class RuntimeCollectionsTest < Minitest::Test
  include RuntimeTestHelper

  def test_native_proc_and_hash_defaults_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      callback = -> (key) do
        GC.start
        throw :target, key
      end
      p [:call, :[], :===, :yield].map { |name|
        catch(:target) { [:checked, DispatchProbe.checked_throw(callback, name, name)] }
      }

      defaults = Hash.new { |hash, key| callback.call([hash.size, key]) }
      p [:[], :default].map { |name|
        catch(:target) { [:checked, DispatchProbe.checked_throw(defaults, name, name)] }
      }

      overridden = {}
      def overridden.default(key)
        throw :target, [:override, key]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(overridden, :[], :missing)] }

      local_break = -> { break :local }
      p local_break.call
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :call], [:checked, :[]], [:checked, :===], [:checked, :yield]]
      [[:checked, [0, :[]]], [:checked, [0, :default]]]
      [:checked, [:override, :missing]]
      :local
    OUTPUT
  end

  def test_native_dig_propagates_checked_lookup_and_nested_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      leaf = Object.new
      def leaf.dig(key)
        GC.start
        throw :target, key
      end
      defaulted = Hash.new { |_, key| throw :target, key }
      index = Object.new
      def index.to_int
        throw :target, :coercion
      end
      cases = [
        [[leaf], 0, :array_leaf],
        [{ leaf: leaf }, :leaf, :hash_leaf],
        [defaulted, :default],
        [[1], index],
      ]
      cases.each do |arguments|
        p catch(:target) { [:checked, DispatchProbe.checked_throw(arguments.shift, :dig, *arguments)] }
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [:checked, :array_leaf]
      [:checked, :hash_leaf]
      [:checked, :default]
      [:checked, :coercion]
    OUTPUT
  end

  def test_native_fetch_bindings_return_checked_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [[[:first], 0, 9], [{ found: :first }, :found, :missing]].each do |receiver, present, missing|
        single = catch(:target) do
          result = DispatchProbe.checked_throw(receiver, :fetch, missing) do |key|
            GC.start
            throw :target, key
          end
          [:checked, result]
        end
        multiple = catch(:target) do
          result = DispatchProbe.checked_throw(receiver, :fetch_values, present, missing) do |key|
            GC.start
            throw :target, key
          end
          [:checked, result]
        end
        p [single, multiple]
      end

      index = Object.new
      def index.to_int
        throw :target, :conversion
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw([:first], :fetch, index)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, 9], [:checked, 9]]
      [[:checked, :missing], [:checked, :missing]]
      [:checked, :conversion]
    OUTPUT
  end

  def test_native_hash_transformations_return_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      hash = { first: 1, stop: 2 }
      pair = Object.new
      def pair.to_ary
        GC.start
        throw :target, :coercion
      end
      result = catch(:target) do
        [:checked, DispatchProbe.checked_throw(hash, :to_h) { |key, value| key == :stop ? pair : [key, value] }]
      end
      hash[:inserted] = 3
      p [result, hash.to_a]

      [:merge, :merge!, :update].each do |method|
        receiver = { first: 1, stop: 2 }
        source = { first: 10, stop: 20, unread: 30 }
        result = catch(:target) do
          value = DispatchProbe.checked_throw(receiver, method, source) do |key, old, incoming|
            GC.start
            throw :target, :conflict if key == :stop
            old + incoming
          end
          [:checked, value]
        end
        source[:inserted] = 40
        p [method, result, receiver.to_a, source.keys]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :coercion], [[:first, 1], [:stop, 2], [:inserted, 3]]]
      [:merge, [:checked, :conflict], [[:first, 1], [:stop, 2]], [:first, :stop, :unread, :inserted]]
      [:merge!, [:checked, :conflict], [[:first, 11], [:stop, 2]], [:first, :stop, :unread, :inserted]]
      [:update, [:checked, :conflict], [[:first, 11], [:stop, 2]], [:first, :stop, :unread, :inserted]]
    OUTPUT
  end

  def test_native_hash_traversal_releases_its_cursor_before_returning_a_checked_throw
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:each, :each_pair, :delete_if, :keep_if].each do |method|
        hash = { dropped: 1, stop: 2, unread: 3 }
        visited = []
        result = catch(:target) do
          value = DispatchProbe.checked_throw(hash, method) do |key, value|
            visited << [key, value]
            GC.start
            throw :target, :stopped if key == :stop
            method == :delete_if
          end
          [:checked, value]
        end
        hash[:inserted] = 4
        p [result, visited, hash.keys]
      end

      hash = {}
      def hash.enum_for(name)
        throw :target, [name, block_given?]
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(hash, :each_pair)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:dropped, :stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:dropped, :stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:stop, :unread, :inserted]]
      [[:checked, :stopped], [[:dropped, 1], [:stop, 2]], [:stop, :unread, :inserted]]
      [:checked, [:each, true]]
    OUTPUT
  end

  def test_native_array_filters_compact_before_returning_a_checked_throw
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:select, :filter, :reject, :select!, :filter!, :reject!, :keep_if, :delete_if].each do |method|
        array = [0, 1, 2, 3]
        keep_truthy = ![:reject, :reject!, :delete_if].include?(method)
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            GC.start
            throw :target, :stopped if item == 2
            item == 0 ? !keep_truthy : keep_truthy
          end
          [:checked, value]
        end
        p [method, result, array]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [:select, [:checked, :stopped], [0, 1, 2, 3]]
      [:filter, [:checked, :stopped], [0, 1, 2, 3]]
      [:reject, [:checked, :stopped], [0, 1, 2, 3]]
      [:select!, [:checked, :stopped], [1, 2, 3]]
      [:filter!, [:checked, :stopped], [1, 2, 3]]
      [:reject!, [:checked, :stopped], [1, 2, 3]]
      [:keep_if, [:checked, :stopped], [1, 2, 3]]
      [:delete_if, [:checked, :stopped], [1, 2, 3]]
    OUTPUT
  end

  def test_native_array_traversal_returns_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      array = [0, 1, 2]
      def array.enum_for(name)
        throw :target, [name, block_given?]
      end

      [:each, :each_index, :reverse_each, :drop_while].each do |method|
        visited = []
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            visited << item
            throw :target, :stopped if item == 1
            true
          end
          [:checked, value]
        end
        enum = catch(:target) { [:checked, DispatchProbe.checked_throw(array, method)] }
        p [result, visited, enum]
      end
    RUBY
    assert_program(code, <<~OUTPUT)
      [[:checked, :stopped], [0, 1], [:checked, [:each, true]]]
      [[:checked, :stopped], [0, 1], [:checked, [:each_index, true]]]
      [[:checked, :stopped], [2, 1], [:checked, [:reverse_each, true]]]
      [[:checked, :stopped], [0, 1], [:checked, [:drop_while, false]]]
    OUTPUT
  end

  def test_native_array_map_returns_checked_block_exits
    code = <<~RUBY
      require 'natalie/inline'
      require #{File.join(ROOT, 'test/support/llvm/fixture.cpp').inspect}
      class DispatchProbe
        __bind_static_method__ :checked_throw, :LlvmFixture_checked_throw
      end

      [:map, :collect, :map!, :collect!].each do |method|
        array = [1, 2, 3]
        result = catch(:target) do
          value = DispatchProbe.checked_throw(array, method) do |item|
            GC.start
            throw :target, :stopped if item == 2
            item * 10
          end
          [:checked, value]
        end
        p [method, result, array]
      end

      array = []
      def array.enum_for(*)
        throw :target, :map_enumerator
      end
      p catch(:target) { [:checked, DispatchProbe.checked_throw(array, :map)] }
    RUBY
    assert_program(code, <<~OUTPUT)
      [:map, [:checked, :stopped], [1, 2, 3]]
      [:collect, [:checked, :stopped], [1, 2, 3]]
      [:map!, [:checked, :stopped], [10, 2, 3]]
      [:collect!, [:checked, :stopped], [10, 2, 3]]
      [:checked, :map_enumerator]
    OUTPUT
  end
end
