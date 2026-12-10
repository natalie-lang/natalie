# frozen_string_literal: true

require 'rbconfig'

# Run mkmf on the host Ruby, but probe and compile against Natalie's headers.
headers = File.expand_path('../include/natalie/cext', __dir__)
[RbConfig::CONFIG, RbConfig::MAKEFILE_CONFIG].each do |config|
  config['rubyhdrdir'] = headers
  config['rubyarchhdrdir'] = headers
  %w[LIBRUBYARG LIBRUBYARG_SHARED LIBRUBYARG_STATIC].each { |key| config[key] = '' }
end
