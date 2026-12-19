module Natalie
  class CompiledERB
    def initialize(render)
      @render = render
    end

    def result(context)
      raise TypeError, 'expected a Binding' unless ::Binding === context

      @render.call(context)
    end
  end
end

define_macro! 'erb!' do |call|
  require 'erb'
  template = call.literal_string(0)
  source = "->(_erbout = nil) do\n#{ERB.new(template).src}\nend.call"
  # A literal eval body is compiled ahead of time and reads the runtime binding.
  call.expand_ruby("::Natalie::CompiledERB.new(->(context) { context.eval(#{source.dump}) })", inputs: {})
end

define_macro! 'erb_file!' do |call|
  path = File.expand_path(call.literal_string(0), File.dirname(call.path))
  template = File.read(path)
  call.expand_ruby("erb!(#{template.dump}).result(binding)", inputs: { path => template })
end
