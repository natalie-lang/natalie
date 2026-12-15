class Binding
  def eval(source, filename = nil, lineno = 1)
    raise TypeError, 'eval() only works on static strings in standalone executables'
  end
end
