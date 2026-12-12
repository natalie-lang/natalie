require 'rubygems'
require_relative 'natalie-gem-extension'
require_relative '../lib/natalie/gem_extensions'

Gem::Ext::Builder.prepend(NatalieGemExtension)
Gem.platforms = [Gem::Platform::RUBY]

Gem.post_install do |installer|
  spec = installer.spec
  next unless spec.platform == Gem::Platform::RUBY && spec.extensions.empty?

  gem_dir = installer.gem_dir
  feature =
    [spec.name, spec.name.tr('-', '/')].find do |name|
      spec.require_paths.any? { |path| File.file?(File.join(gem_dir, path, "#{name}.rb")) }
    end
  next unless feature

  root = File.expand_path('..', __dir__)
  compiler = File.join(root, 'bin/natalie')
  env = {
    'GEM_HOME' => installer.gem_home,
    'GEM_PATH' => ([installer.gem_home] + Gem.path).uniq.join(File::PATH_SEPARATOR),
  }
  code = "gem #{spec.name.dump}, #{("= #{spec.version}").dump}; require #{feature.dump}"
  unless system(env, compiler, "--precompile-gem=#{gem_dir}", '-e', code, chdir: root)
    warn "Natalie could not precompile #{spec.full_name}. The gem is installed."
  end
end
