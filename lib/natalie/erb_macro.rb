define_macro! 'erb!' do |call|
  require 'erb'
  template = call.literal_string(0)
  call.expand_ruby(ERB.new(template).src, locals: ['_erbout'])
end
