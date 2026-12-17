require_relative 'support/sanitizer_instrumentation'

class AsanFiberTest < Minitest::Test
  def test_gc_preserves_a_local_on_a_suspended_fiber_stack
    source = <<~RUBY
      fiber = Fiber.new do
        value = String.new('fiber local')
        Fiber.yield :waiting
        value << ' survived'
      end

      raise 'fiber did not suspend' unless fiber.resume == :waiting
      GC.start
      raise 'fiber local was lost during GC' unless fiber.resume == 'fiber local survived'
    RUBY

    Dir.mktmpdir('natalie-asan-fiber') do |dir|
      executable = File.join(dir, 'fiber')
      Command.new(RbConfig.ruby, 'exe/natalie', '--disable-gems', '-c', executable, '-e', source, timeout: 120).run
      output = Command.new(executable, timeout: 20).run
      assert_empty output
    end
  end
end
