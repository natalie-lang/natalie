require_relative 'nat_binary'
require 'rbconfig'
require 'tempfile'

$LOAD_PATH.unshift File.expand_path('../../ext/mspec/lib', __dir__)
ENV['RUBY_EXE'] ||= RUBY_ENGINE == 'natalie' ? NAT_BINARY : RbConfig.ruby
ENV['RUBY_FLAGS'] ||= ''

require 'mspec'
require 'mspec/utils/script'
