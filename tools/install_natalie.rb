require 'digest'
require 'json'
require 'fileutils'
require 'rbconfig'
require 'shellwords'
require 'tmpdir'

module InstallNatalie
  extend self

  LAUNCHERS = {
    'natalie' => '../libexec/natalie/bin/natalie',
    'natalie-gem' => '../libexec/natalie/bin/gem',
    'natalie-bundle' => '../libexec/natalie/bin/gem',
    'natalie-bundler' => '../libexec/natalie/bin/gem',
  }.freeze
  MARKER = '.natalie-install'.freeze
  LAUNCHER_HEADER = "#!/bin/sh\n# Natalie install launcher\n".freeze

  def check(prefix, bindir: nil)
    payload = File.join(prefix, 'libexec/natalie')
    if File.symlink?(payload) || (File.exist?(payload) && !File.file?(File.join(payload, MARKER)))
      abort "Cannot replace an existing directory at #{payload.inspect}"
    end

    LAUNCHERS.each do |name, target|
      path = File.join(prefix, 'bin', name)
      next unless File.exist?(path) || File.symlink?(path)
      next if File.symlink?(path) && File.readlink(path) == target
      if !File.symlink?(path) && File.file?(path) && File.binread(path, LAUNCHER_HEADER.bytesize) == LAUNCHER_HEADER
        next
      end

      abort "Cannot replace an existing file at #{path.inspect}"
    end
    check_external_links(prefix, bindir)
  end

  def install(prefix, compiler, bindir: nil)
    libexec = File.join(prefix, 'libexec')
    prefix_bin = File.join(prefix, 'bin')
    payload = File.join(libexec, 'natalie')
    FileUtils.mkdir_p([libexec, prefix_bin])
    File.open(File.join(libexec, '.natalie-install.lock'), File::RDWR | File::CREAT) do |lock|
      lock.flock(File::LOCK_EX)
      check(prefix, bindir:)
      Dir.mktmpdir('.natalie-', prefix_bin) do |launchers|
        LAUNCHERS.each { |name, target| File.symlink(target, File.join(launchers, name)) }
        Dir.mktmpdir('.natalie-', libexec) do |directory|
          staged = File.join(directory, 'new')
          previous = File.join(directory, 'previous')
          stage(staged, compiler)
          yield staged
          File.rename(payload, previous) if File.directory?(payload)
          begin
            File.rename(staged, payload)
          rescue SystemCallError
            File.rename(previous, payload) if File.directory?(previous)
            raise
          end
        end
        LAUNCHERS.each_key { |name| File.rename(File.join(launchers, name), File.join(prefix_bin, name)) }
      end
      install_external_links(prefix, bindir)
    end
  end

  private

  def external_links(prefix, bindir)
    prefix_bin = File.join(prefix, 'bin')
    return [] if !bindir || bindir == prefix_bin || File.identical?(bindir, prefix_bin)

    LAUNCHERS.keys.map { |name| [File.join(bindir, name), File.join(prefix_bin, name)] }
  end

  def matching_link?(path, target)
    File.symlink?(path) && File.expand_path(File.readlink(path), File.dirname(path)) == target
  end

  def check_external_links(prefix, bindir)
    if bindir && (File.exist?(bindir) || File.symlink?(bindir)) && !File.directory?(bindir)
      abort "Command directory is not a directory at #{bindir.inspect}"
    end

    external_links(prefix, bindir).each do |path, target|
      next unless File.exist?(path) || File.symlink?(path)
      next if matching_link?(path, target)

      abort "Cannot replace an existing file at #{path.inspect}"
    end
  end

  def install_external_links(prefix, bindir)
    links = external_links(prefix, bindir)
    return if links.empty?

    FileUtils.mkdir_p(bindir)
    links.each do |path, target|
      File.symlink(target, path)
    rescue Errno::EEXIST
      raise unless matching_link?(path, target)
    end
  end

  def stage(directory, compiler)
    runtime = RbConfig::CONFIG.fetch('DLEXT')
    shared = RbConfig::CONFIG.fetch('SOEXT')
    files = %w[
      LICENSE
      .build
      lib
      include
      bin/gem
      exe/natalie-gem.rb
      exe/natalie-gem-extension.rb
      exe/natalie-gem-precompile.rb
      ext/gem-patches
      build/generated/numbers.rb
      build/libnatalie.a
      build/libnatalie_base.a
      build/libnatalie_runtime.rmeta
      build/natalie-gem-resolve
      build/onigmo/include
      build/onigmo/lib
      build/prism/include
      build/prism/lib
      build/rubygems/lib
      build/stdlib/default_specs.rb
      build/stdlib/gems
      build/stdlib/lib
      build/stdlib/specifications
      build/bundled-gems/extensions
      build/bundled-gems/gems
      build/bundled-gems/specifications
      build/zlib/zconf.h
      build/zlib/zlib.h
    ]
    files.concat(["build/libnatalie_base.#{runtime}", "build/libnat.#{shared}"])
    files.concat(Dir.glob('build/zlib/libz.*'))
    files.each { |path| copy(path, directory, path) }
    clean_gem_link_flags(directory)
    install_rubygems_cache(directory)
    copy(compiler, directory, 'bin/natalie')
    copy('build/natalie-gem', directory, 'bin/natalie-gem')
    copy('build/natalie-bundle', directory, 'bin/natalie-bundle')
    copy("build/libprism.#{shared}", directory, "build/prism/libprism.#{shared}")
    File.write(File.join(directory, MARKER), "Natalie installation\n")
  end

  def install_rubygems_cache(directory)
    cache = 'build/rubygems-cache'
    manifest = JSON.parse(File.read("#{cache}/manifest.json"))
    archive = File.join(cache, manifest.fetch('archive'))
    copy(archive, directory, archive)
    # The archive is distributed with its compiler and native libraries.
    # Do not require the build machine's LLVM path or SDK on the target.
    manifest['identity'] = manifest.fetch('identity').take(2)
    root = File.realpath('.')
    manifest
      .fetch('inputs')
      .each_key do |path|
        next unless path.end_with?('.natext')
        installed = File.join(directory, path.delete_prefix("#{root}/"))
        manifest['inputs'][path] = Digest::SHA256.file(installed).hexdigest
      end
    manifest.fetch('archives').each_value { |flags| flags.reject! { |flag| flag.start_with?('-L') } }
    json = JSON.generate(manifest).gsub(JSON.generate("#{root}/")[1...-1], '@NATALIE_ROOT@/')
    File.write(File.join(directory, cache, 'manifest.json'), json)
  end

  def clean_gem_link_flags(directory)
    build_path_flags = %w[build/stdlib build/bundled-gems].map { |path| "-L#{File.realpath(path)}/" }
    Dir
      .glob(File.join(directory, 'build/{stdlib/lib,bundled-gems/extensions}/**/*.natext'))
      .each do |manifest|
        lines =
          File
            .readlines(manifest)
            .filter_map do |line|
              next line unless line.start_with?('link ')

              flags =
                Shellwords.split(line.delete_prefix('link ')).reject { |flag| flag.start_with?(*build_path_flags) }
              "link #{flags.shelljoin}\n" unless flags.empty?
            end
        File.write(manifest, lines.join)
      end
  end

  def copy(source, directory, relative)
    target = File.join(directory, relative)
    FileUtils.mkdir_p(File.dirname(target))
    FileUtils.cp_r(source, target, preserve: true, dereference_root: false)
  end
end
