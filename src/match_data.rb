class MatchData
  def integer_at(index, base = 10)
    self[index]&.to_i(base)
  end
end
