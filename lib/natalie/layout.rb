module Natalie
  module Layout
    PREFIX = RUBY_ENGINE == 'natalie' ? RbConfig::NATALIE_INSTALL_PREFIX : nil
    ROOT = (PREFIX ? File.join(PREFIX, 'libexec/natalie') : File.expand_path('../..', __dir__)).freeze
    LIB_DIR = File.join(ROOT, 'lib').freeze
    BUILD_DIR = File.join(ROOT, 'build').freeze
    NATIVE_DIR = File.join(BUILD_DIR, 'native').freeze

    def self.default_gem_home
      return File.join(ROOT, '.gem') unless PREFIX

      data = ENV['XDG_DATA_HOME']
      data = File.join(Dir.home, '.local/share') if data.nil? || data.empty?
      File.join(data, 'natalie/gems')
    end
  end
end
