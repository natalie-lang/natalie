require_relative '../spec_helper'

describe 'Object and module runtime behavior' do
  it 'passes the coerced name and visibility flag to respond_to_missing?' do
    probes = []
    receiver = Object.new
    receiver.define_singleton_method(:respond_to_missing?) do |name, include_all|
      probes << [name, include_all]
      true
    end
    receiver.singleton_class.class_eval { private def hidden = :hidden }
    name = Object.new
    conversions = []
    name.define_singleton_method(:to_str) do
      conversions << :called
      'virtual'
    end

    receiver.respond_to?(name).should == true
    receiver.respond_to?('virtual', :all).should == true
    receiver.respond_to?('hidden').should == true
    receiver.respond_to?(:hidden, true).should == true
    conversions.should == [:called]
    probes.should == [[:virtual, false], [:virtual, true], [:hidden, false]]
  end

  it 'keeps the missing-method reason with the fiber that dispatched it' do
    receiver =
      Class
        .new do
          private def hidden = :private

          def method_missing(name, *)
            Fiber.yield :in_handler
            super
          end
        end
        .new

    fiber =
      Fiber.new do
        begin
          receiver.public_send(:hidden)
        rescue NoMethodError => error
          [error.name, error.message]
        end
      end
    fiber.resume.should == :in_handler
    -> { Object.new.send(:method_missing, :runtime_missing_explicit) }.should raise_error(
                 NoMethodError,
                 /undefined method/,
               )
    name, message = fiber.resume
    name.should == :hidden
    message.should =~ /private method/
  end

  it 'reports the outer method name after a nested method_missing failure' do
    receiver =
      Class
        .new do
          private def hidden = :private

          def method_missing(name, *)
            if name == :hidden
              begin
                public_send(:runtime_missing_nested)
              rescue NoMethodError
              end
            end
            super
          end
        end
        .new

    -> { receiver.public_send(:hidden) }.should raise_error(NoMethodError, /method ['`]hidden'/)
  end

  it 'forwards the current argument window, keywords, and block to missing methods' do
    receiver =
      Class
        .new do
          def respond_to_missing?(name, include_private)
            name == :virtual || super
          end

          private

          def method_missing(name, *values, tag:, &block)
            GC.start
            [name, values, tag, block.call(tag)]
          end
        end
        .new

    values = (0...512).to_a << { positional: true }
    receiver.public_send(:virtual, *values, tag: :send) { |tag| [tag] }.should == [:virtual, values, :send, [:send]]
    receiver.method(:virtual).call(*values, tag: :bound) { |tag| [tag] }.should == [:virtual, values, :bound, [:bound]]
  end

  it 'checks private visibility on immediate and heap integer receivers' do
    Integer.class_eval { private def runtime_private_dispatch_marker = :called }

    [1, 1 << 100].each do |integer|
      integer.send(:runtime_private_dispatch_marker).should == :called
      -> { integer.public_send(:runtime_private_dispatch_marker) }.should raise_error(NoMethodError, /private method/)
    end
  ensure
    Integer.send(:remove_method, :runtime_private_dispatch_marker)
  end

  it 'uses builtin integer classes and checks singleton ancestry for membership' do
    [1, 1 << 100].each do |integer|
      integer.class.should equal(Integer)
      integer.is_a?(Numeric).should == true
      -> { integer.singleton_class }.should raise_error(TypeError)
    end
    [nil, true, false].each { |value| value.singleton_class.should equal(value.class) }

    extension = Module.new
    object = Object.new
    object.singleton_class.prepend(extension)
    GC.start
    object.class.should equal(Object)
    object.is_a?(extension).should == true
    (extension === object).should == true
    Object.new.is_a?(extension).should == false
  end

  it 'copies singleton methods onto a mutable singleton class when cloning without freezing' do
    hook_calls = []
    original = Object.new
    def original.marker = :copied
    singleton = original.singleton_class
    singleton.define_singleton_method(:initialize_clone) { |*| hook_calls << :singleton_hook }
    singleton.freeze
    original.clone.singleton_class.frozen?.should == false
    original.freeze

    copy = original.clone(freeze: false)
    copy.singleton_class.frozen?.should == false
    copy.marker.should == :copied
    def copy.extra = :added
    copy.extra.should == :added
    hook_calls.should == []
    singleton.frozen?.should == true

    klass = Class.new
    def klass.marker = :class_method
    klass.freeze
    [klass.dup, klass.clone(freeze: false)].each do |class_copy|
      class_copy.singleton_class.frozen?.should == false
      class_copy.marker.should == :class_method
    end
  end

  it 'forwards an explicit freeze boolean to the clone hook before freezing the copy' do
    klass =
      Class.new do
        attr_reader :hook_state

        private

        def initialize_clone(original, **keywords)
          GC.start
          @hook_state = [original, keywords, frozen?]
        end
      end
    original = klass.new
    implicit = original.clone(freeze: nil)
    implicit.hook_state.should == [original, {}, false]
    implicit.frozen?.should == false

    explicit = original.clone(freeze: true)
    explicit.hook_state.should == [original, { freeze: true }, false]
    explicit.frozen?.should == true
    -> { :immutable.clone(freeze: false) }.should raise_error(ArgumentError, "can't unfreeze Symbol")
  end

  it 'preserves a non-local exit from a private duplication hook' do
    events = []
    klass =
      Class.new(String) do
        define_method(:initialize_dup) do |original|
          super(original)
          GC.start
          events << [original.equal?(self), self == original, @payload]
          throw :dup_exit, :stopped
        ensure
          events << :hook_ensure
        end
        private :initialize_dup
      end
    original = klass.new('content')
    original.instance_variable_set(:@payload, :copied)

    result =
      catch(:dup_exit) do
        begin
          original.dup
        ensure
          events << :caller_ensure
        end
      end
    result.should == :stopped
    events.should == [[false, true, :copied], :hook_ensure, :caller_ensure]
  end

  it 'retains class, singleton, and ivar state through collection and copying' do
    object =
      Class
        .new do
          attr_reader :payload

          def initialize
            @payload = ['state']
          end
        end
        .new
    def object.marker = :singleton
    object.freeze
    GC.start

    object.singleton_class.frozen?.should == true
    duplicate = object.dup
    clone = object.clone
    unfrozen_clone = object.clone(freeze: false)
    [duplicate, clone, unfrozen_clone].each do |copy|
      copy.class.should equal(object.class)
      copy.payload.should equal(object.payload)
    end
    duplicate.frozen?.should == false
    duplicate.respond_to?(:marker).should == false
    clone.frozen?.should == true
    clone.marker.should == :singleton
    unfrozen_clone.frozen?.should == false
    unfrozen_clone.marker.should == :singleton
  end

  it 'distinguishes an unset compiled ivar from nil and propagates a frozen write' do
    receiver = Object.new
    receiver.instance_eval do
      @entry.should be_nil
      defined?(@entry).should be_nil
      @entry = nil
      defined?(@entry).should == 'instance-variable'
      @entry.should be_nil
      @entry = :stored
      freeze
    end

    events = []
    -> do
      receiver.instance_eval do
        begin
          @entry = :overwritten
        ensure
          events << @entry
        end
      end
    end.should raise_error(FrozenError)
    events.should == [:stored]
    receiver.instance_variable_get(:@entry).should == :stored
  end

  it 'defines methods on the top-level receiver during instance evaluation' do
    instance_eval do
      def runtime_eval_marker
        :installed
      end
    end

    runtime_eval_marker.should == :installed
    singleton_class.instance_methods(false).should include(:runtime_eval_marker)
    Object.private_instance_methods(false).should_not include(:runtime_eval_marker)
  end

  it 'runs ensure when a method definition is rejected by a frozen receiver' do
    receiver = Object.new.freeze
    events = []

    -> do
      receiver.instance_eval do
        begin
          def rejected_method
          end
        ensure
          events << :ensured
        end
      end
    end.should raise_error(FrozenError)

    events.should == [:ensured]
  end

  it 'module function preserves closures and parameter metadata' do
    -> do
      module Example
        offset = 40
        define_method(:calculate) { |value, increment: 1| offset + value + increment }
        module_function :calculate
        class << self
          alias result calculate
        end
      end
      GC.start
      p [Example.calculate(1), Example.result(1, increment: 2)]
      p Example.method(:calculate).parameters
    end.should output("[42, 43]\n[[:req, :value], [:key, :increment]]\n", '')
  end

  it 'class and module initializers run blocks and propagate exits' do
    -> do
      parent = Class.new
      klass =
        Class.new(parent) do |receiver|
          GC.start
          p [equal?(receiver), superclass.equal?(parent)]
          :ignored
        end
      mod =
        Module.new do |receiver|
          GC.start
          @initialized = equal?(receiver)
          :ignored
        end
      p [klass.superclass.equal?(parent), mod.instance_variable_get(:@initialized)]

      [Class, Module].each do |type|
        events = []
        result =
          catch(:initializer_exit) do
            type.new do
              begin
                throw :initializer_exit, :exited
              ensure
                events << :ensured
              end
            end
          end
        p events << result
      end
    end.should output("[true, true]\n[true, true]\n[:ensured, :exited]\n[:ensured, :exited]\n", '')
  end

  it 'instance evaluation rebinds only the invoked block and forwards keywords' do
    -> do
      captured = self
      receiver = Object.new
      block =
        proc do |argument, key: nil|
          if equal?(receiver)
            GC.start
            key ? [argument, key, block.call] : [argument.equal?(receiver), block.call]
          else
            equal?(captured)
          end
        end
      p receiver.instance_eval(&block)
      p receiver.instance_exec(:positional, key: :keyword, &block)
      events = []
      result =
        catch(:finished) do
          receiver.instance_eval do
            begin
              throw :finished, :exited
            ensure
              events << :ensured
            end
          end
        end
      p events << result
      p block.call
    end.should output("[true, true]\n[:positional, :keyword, true]\n[:ensured, :exited]\ntrue\n", '')
  end

  it 'instance evaluation scope does not leak from a suspended fiber' do
    -> do
      receiver = Object.new
      paused =
        Fiber.new do
          receiver.instance_eval do
            Fiber.yield
            def inside
              :inside
            end
          end
        end
      paused.resume
      GC.start
      def outside_instance_evaluation
      end
      paused.resume
      p [Object.private_instance_methods(false).include?(:outside_instance_evaluation), receiver.inside]
    end.should output("[true, :inside]\n", '')
  end

  it 'module evaluation preserves the reused block and forwards arguments' do
    -> do
      module EvaluationSource
        VALUE = :lexical
        BLOCK = proc { [self, VALUE, Module.nesting] }
      end
      class EvaluationTarget
        VALUE = :target
      end

      block = EvaluationSource::BLOCK
      within_target = [EvaluationTarget, :lexical, [EvaluationSource]]
      captured = [EvaluationSource, :lexical, [EvaluationSource]]
      p [
          EvaluationTarget.class_eval(&block) == within_target,
          block.call == captured,
          EvaluationTarget.module_exec(&block) == within_target,
          block.call == captured,
        ]
      p EvaluationTarget.class_exec(:positional, key: :keyword) { |arg, key:| [equal?(EvaluationTarget), arg, key] }
      p EvaluationTarget.module_eval('VALUE')
    end.should output("[true, true, true, true]\n[true, :positional, :keyword]\n:target\n", '')
  end

  it 'module evaluation restores method defaults after checked exits' do
    -> do
      class EvaluationVisibility
        private

        module_eval do
          def eval_public
          end
        end
        module_exec do
          def exec_public
          end
        end
        def outer_private
        end
      end
      p EvaluationVisibility.public_instance_methods(false).sort
      p EvaluationVisibility.private_instance_methods(false).sort

      %i[module_eval module_exec].each do |operation|
        target = Class.new
        catch(:finished) do
          target.send(operation) do
            private

            def hidden
            end
            throw :finished
          end
        end
        target.send(:define_method, :visible) {}
        p [target.private_instance_methods(false).sort, target.public_instance_methods(false).sort]
      end
    end.should output(
                 "[:eval_public, :exec_public]\n[:outer_private]\n[[:hidden], [:visible]]\n[[:hidden], [:visible]]\n",
                 '',
               )
  end

  it 'module evaluation keeps method defaults on the current fiber' do
    -> do
      %i[module_eval module_exec].each do |operation|
        target = Class.new
        paused =
          Fiber.new do
            target.send(operation) do
              private

              Fiber.yield
              target.module_eval do
                def nested
                end
              end
              def inside
              end
            end
          end
        paused.resume
        GC.start
        target.send(:define_method, :outside) {}
        paused.resume
        p [target.private_instance_methods(false).sort, target.public_instance_methods(false).sort]
      end
    end.should output("[[:inside], [:nested, :outside]]\n[[:inside], [:nested, :outside]]\n", '')
  end

  it 'singleton class operations preserve frozen state and checked exits' do
    -> do
      type =
        Class.new do
          def inspect
            GC.start
            'receiver'
          end
        end
      receiver = type.new.freeze
      singleton = receiver.singleton_class
      p [singleton.frozen?, singleton.superclass.equal?(type), singleton.equal?(receiver.singleton_class)]

      operations = [
        -> { :immediate.singleton_class },
        -> do
          class << :immediate
            raise 'unexpected class body'
          end
        end,
        -> do
          number = 7
          def number.marker
          end
        end,
      ]
      p operations.map { |operation|
          events = []
          begin
            begin
              operation.call
            ensure
              events << :ensured
            end
          rescue TypeError
            events << :type_error
          end
          events
        }
    end.should output(
                 "[true, true, true]\n[[:ensured, :type_error], [:ensured, :type_error], [:ensured, :type_error]]\n",
                 '',
               )
  end

  it 'subclasses preserve deep singleton chains and instance types' do
    -> do
      class SubclassChainParent < String
        def self.inherited_method = :class_method
      end
      parent_singleton = SubclassChainParent.singleton_class
      parent_metaclass = parent_singleton.singleton_class

      class SubclassChainChild < SubclassChainParent
      end
      anonymous = Class.new(SubclassChainParent)
      child_singleton = SubclassChainChild.singleton_class
      child_metaclass = child_singleton.singleton_class
      GC.start

      p [
          child_singleton.superclass.equal?(parent_singleton),
          child_metaclass.superclass.equal?(parent_metaclass),
          SubclassChainChild.inherited_method,
          child_metaclass.inspect,
          SubclassChainChild.new('contents').to_s,
        ]
      p [
          anonymous.name.nil?,
          anonymous.singleton_class.superclass.equal?(parent_singleton),
          anonymous.singleton_class.singleton_class.superclass.equal?(parent_metaclass),
        ]
    end.should output(
                 "[true, true, :class_method, \"#<Class:#<Class:SubclassChainChild>>\", \"contents\"]\n[true, true, true]\n",
                 '',
               )
  end

  it 'singleton class traces its attached class' do
    -> do
      def build_singleton
        owner = Class.new(String)
        owner.class_variable_set(:@@answer, 'retained')
        singleton = owner.singleton_class
        owner = nil
        singleton
      end

      singleton = build_singleton
      # Reuse stack frames before forcing a conservative collection.
      40.times { Class.new(String) }
      GC.start
      p [singleton.singleton_class?, singleton.class_variable_get(:@@answer)]
    end.should output("[true, \"retained\"]\n", '')
  end

  it 'class and module initializers keep a reused proc receiver' do
    -> do
      outer = self
      checks = []
      exit_early = false
      initializer =
        proc do |receiver|
          if receiver
            checks << equal?(receiver)
            checks << initializer.call
            throw :initializer_exit, :exited if exit_early
          else
            equal?(outer)
          end
        end

      Class.new(&initializer)
      checks << initializer.call
      exit_early = true
      checks << catch(:initializer_exit) { Module.new(&initializer) }
      checks << initializer.call
      p checks
    end.should output("[true, true, true, true, true, :exited, true]\n", '')
  end
end
