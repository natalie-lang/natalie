require 'digest/md5'
require 'digest/sha1'
require 'digest/sha2'

module Digest
  def self.hexencode(str)
    str = str.to_str if !str.is_a?(String) && str.respond_to?(:to_str)
    raise TypeError, "no implicit conversion of #{str.nil? ? 'nil' : str.class} into String" unless str.is_a?(String)
    str.unpack1('H*')
  end
end

def Digest(name)
  name = name.to_sym
  return Digest.const_get(name, false) if Digest.const_defined?(name, false)

  library = File.join('digest', name.to_s.downcase)
  raise LoadError, "library not found for class Digest::#{name} -- #{library}"
end
