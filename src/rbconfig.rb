module RbConfig
  def self.installed_prefix(executable)
    return unless executable

    unless executable.include?(File::SEPARATOR)
      executable =
        ENV
          .fetch('PATH', '')
          .split(File::PATH_SEPARATOR, -1)
          .map { |directory| File.expand_path(executable, directory) }
          .find { |candidate| File.file?(candidate) && File.executable?(candidate) }
      return unless executable
    end

    executable = File.realpath(executable)
    prefix = File.dirname(executable, 4)
    payload = File.join(prefix, 'libexec/natalie')
    return unless File.dirname(executable) == File.join(payload, 'bin')
    return unless %w[natalie natalie-gem natalie-bundle].include?(File.basename(executable))

    prefix if File.file?(File.join(payload, '.natalie-install'))
  rescue SystemCallError
    nil
  end
  private_class_method :installed_prefix

  darwin = RUBY_PLATFORM.include?('darwin')
  ruby_version_parts = RUBY_VERSION.split('.')
  prefix = installed_prefix($exe) || ENV['NAT_INSTALL_PREFIX']
  NATALIE_INSTALL_PREFIX = prefix&.freeze
  root = prefix ? File.join(prefix, 'libexec/natalie') : File.expand_path('..', __dir__)

  CONFIG = {
    'prefix' => (prefix || root).dup,
    'bindir' => File.join(prefix || root, 'bin'),
    'libdir' => File.join(root, 'build'),
    'ruby_install_name' => 'natalie',
    'RUBY_INSTALL_NAME' => 'natalie',
    'EXEEXT' => (RUBY_PLATFORM.include?('msys') ? '.exe' : ''),
    'DLEXT' => (darwin ? 'bundle' : 'so'),
    'SOEXT' => (darwin ? 'dylib' : 'so'),
    'LIBEXT' => 'a',
    'ENABLE_SHARED' => 'no',
    'LIBRUBY' => 'libnatalie.a',
    'LIBPATHENV' => (darwin ? 'DYLD_LIBRARY_PATH' : 'LD_LIBRARY_PATH'),
    'host' => RUBY_PLATFORM.dup,
    'host_alias' => '',
    'host_cpu' => RUBY_PLATFORM.split('-')[0],
    'host_os' => RUBY_PLATFORM.split('-')[1],
    'target_cpu' => RUBY_PLATFORM.split('-')[0],
    'target_os' => RUBY_PLATFORM.split('-')[1],
    'arch' => RUBY_PLATFORM.dup,
    'ruby_version' => "#{ruby_version_parts[0]}.#{ruby_version_parts[1]}.0",
    'optflags' => +'',
    'DLDFLAGS' => '',
    'CC' => 'cc',
    'CXX' => 'c++',
    'LD' => 'ld',
    'AR' => 'ar',
    'STRIP' => 'strip',
    'MAJOR' => ruby_version_parts[0],
    'MINOR' => ruby_version_parts[1],
    'TEENY' => ruby_version_parts[2],
    'PATCHLEVEL' => RUBY_PATCHLEVEL.to_s,
  }
  MAKEFILE_CONFIG = CONFIG.transform_values(&:dup)
  TOPDIR = nil

  def self.ruby
    File.join(CONFIG.fetch('bindir'), CONFIG.fetch('ruby_install_name') + CONFIG.fetch('EXEEXT'))
  end
end
