# frozen_string_literal: true

module Gem
  def self.default_ext_dir_for(base_dir)
    File.join(base_dir, 'extensions', Gem::Platform.local.to_s, 'natalie-1')
  end
end
