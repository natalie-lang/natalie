require_relative '../lib/natalie/host_gems'
require_relative 'support/spec'
require_relative 'support/nat_binary'

def mri_version_at_least?(major, minor, patch)
  RUBY_ENGINE == 'ruby' && (RUBY_VERSION.split('.').map(&:to_i) <=> [major, minor, patch]) >= 0
end
