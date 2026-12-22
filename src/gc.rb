module GC
  def garbage_collect(...) = GC.start(...)

  def self.stat(target = {})
    case target
    when Hash
      target[:heap_live_slots] = rust_call!('nat_rust_gc_live_slots')
      target
    when :heap_live_slots
      rust_call!('nat_rust_gc_live_slots')
    when Symbol
      raise ArgumentError, "unknown key: #{target}"
    else
      raise TypeError, 'non-hash or symbol given'
    end
  end
end
