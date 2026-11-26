class Method
  def <<(other)
    to_proc << other
  end

  def >>(other)
    to_proc >> other
  end
end
