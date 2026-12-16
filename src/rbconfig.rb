module RbConfig
  darwin = RUBY_PLATFORM.include?('darwin')
  ruby_version_parts = RUBY_VERSION.split('.')
  prefix = ENV['NAT_INSTALL_PREFIX']
  root = prefix ? File.join(prefix, 'libexec/natalie') : File.expand_path('..', __dir__)

  CONFIG = {
    'bindir' => File.join(prefix || root, 'bin'),
    'libdir' => File.join(root, 'build'),
    'ruby_install_name' => 'natalie',
    'RUBY_INSTALL_NAME' => 'natalie',
    'EXEEXT' => (RUBY_PLATFORM.include?('msys') ? '.exe' : ''),
    'DLEXT' => (darwin ? 'bundle' : 'so'),
    'SOEXT' => (darwin ? 'dylib' : 'so'),
    'ENABLE_SHARED' => 'no',
    'LIBRUBY' => 'libnatalie.a',
    'LIBPATHENV' => (darwin ? 'DYLD_LIBRARY_PATH' : 'LD_LIBRARY_PATH'),
    'host_cpu' => RUBY_PLATFORM.split('-')[0],
    'host_os' => RUBY_PLATFORM.split('-')[1],
    'arch' => RUBY_PLATFORM.dup,
    'ruby_version' => "#{ruby_version_parts[0]}.#{ruby_version_parts[1]}.0",
    'AR' => 'ar',
    'STRIP' => 'strip',
    'MAJOR' => ruby_version_parts[0],
    'MINOR' => ruby_version_parts[1],
    'TEENY' => ruby_version_parts[2],
    'PATCHLEVEL' => RUBY_PATCHLEVEL.to_s,
  }.freeze
  TOPDIR = nil

  def self.ruby
    File.join(CONFIG.fetch('bindir'), CONFIG.fetch('ruby_install_name') + CONFIG.fetch('EXEEXT'))
  end
end
