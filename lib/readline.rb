module Readline
  def self.readline(prompt)
    raise TypeError, "wrong argument type #{prompt.class} (expected String)" unless prompt.is_a?(String)

    $stdout.print(prompt)
    ($stdin.gets || '').chomp
  end
end
