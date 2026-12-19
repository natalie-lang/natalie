require 'rubygems'
require_relative 'natalie-gem-extension'
require_relative '../lib/natalie/gem_extensions'
require_relative '../lib/natalie/layout'

Gem::Ext::Builder.prepend(NatalieGemExtension)
Gem.platforms = [Gem::Platform::RUBY]

Gem.post_uninstall { |uninstaller| Gem.natalie_gemspec_loader.remove(uninstaller.spec.loaded_from) }

Gem.post_install do |installer|
  begin
    Gem.natalie_gemspec_loader.install(installer.spec.loaded_from)
  rescue SystemCallError, Gem::InvalidSpecificationException => error
    warn "Could not precompile installed gemspec: #{error.message}"
  end
  spec = installer.spec
  next unless spec.platform == Gem::Platform::RUBY && spec.extensions.empty?

  gem_dir = installer.gem_dir
  root = Natalie::Layout::ROOT
  patch = File.join(root, 'ext', 'gem-patches', "#{spec.full_name}.patch")
  if File.file?(patch)
    raise "Could not patch #{spec.full_name}" unless system('patch', '-f', '-p1', '-i', patch, chdir: gem_dir)
  end

  feature =
    [spec.name, spec.name.tr('-', '/')].find do |name|
      spec.require_paths.any? { |path| File.file?(File.join(gem_dir, path, "#{name}.rb")) }
    end
  next unless feature

  env = {
    'GEM_HOME' => installer.gem_home,
    'GEM_PATH' => ([installer.gem_home] + Gem.path).uniq.join(File::PATH_SEPARATOR),
  }
  code = "gem #{spec.name.dump}, #{("= #{spec.version}").dump}; require #{feature.dump}"
  begin
    warn "Precompiling #{spec.full_name}..."
    pid = Process.spawn(env, RbConfig.ruby, "--precompile-gem=#{gem_dir}", '-e', code, chdir: root)
    _, status = Process.wait2(pid)
    warn "Natalie could not precompile #{spec.full_name}: #{status}. The gem is installed." unless status.success?
  rescue SystemCallError => error
    warn "Natalie could not precompile #{spec.full_name}: #{error.message}. The gem is installed."
  end
end
