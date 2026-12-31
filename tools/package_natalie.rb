require 'open3'
require 'pathname'
require 'tempfile'
require_relative 'install_natalie'
require_relative '../lib/natalie/compiler/native_build'

class PackageNatalie
  DARWIN = RbConfig::CONFIG.fetch('host_os').start_with?('darwin')
  SHARED_EXTENSION = RbConfig::CONFIG.fetch('SOEXT')
  PACKAGES = {
    'openssl' => [%w[ssl crypto], %w[openssl]],
    'libffi' => [%w[ffi], %w[ffi.h ffitarget.h]],
    'yaml-0.1' => [%w[yaml], %w[yaml.h]],
  }.freeze
  # These glibc libraries and the ELF loader come from the target OS.
  SYSTEM_ELF = %r{\A(?:ld-linux[^/]*|lib(?:c|dl|m|mvec|pthread|resolv|rt|util|anl|nss_[^/]+))\.so(?:\.\d+)*\z}

  def self.install(prefix, images, bindir: nil)
    InstallNatalie.install(prefix, images, bindir:) { |root| new(root).bundle(images) }
  end

  def self.create(output, images)
    FileUtils.mkdir_p(File.dirname(output))
    Dir.mktmpdir('natalie-package-') do |directory|
      prefix = File.join(directory, 'natalie')
      install(prefix, images)
      FileUtils.rm_f(File.join(prefix, 'libexec/.natalie-install.lock'))

      Tempfile.create(%w[.natalie- .tar.gz], File.dirname(output)) do |archive|
        archive.close
        system('tar', '-czf', archive.path, '-C', directory, 'natalie', exception: true)
        File.chmod(0o644, archive.path)
        File.rename(archive.path, output)
      end
    end
  end

  def initialize(root)
    @root = root
    @native = File.join(root, 'build/native')
    @images = {}
    @libraries = {}
  end

  def bundle(images)
    FileUtils.mkdir_p(File.join(@native, 'include'))
    copy_notices(File.join(command(ENV.fetch('LLVM_CONFIG', 'llvm-config'), '--libdir'), 'libLLVMCore.a'))
    PACKAGES.each { |package, (libraries, headers)| copy_package(package, libraries, headers) }
    compile_rust_extensions

    images.each { |destination, source| @images[File.realpath(source)] = File.join(@root, destination) }

    if RUBY_PLATFORM.include?('linux')
      # Strip build-time search paths from the prebuilt parser and zlib too.
      @images[File.realpath('build/libprism.so')] = File.join(@root, 'build/prism/libprism.so')
      @images[File.realpath('build/zlib/libz.so')] = File.realpath(File.join(@root, 'build/zlib/libz.so'))
    end

    # Processing an image can discover additional libraries to include.
    until @images.empty?
      source, destination = @images.shift
      DARWIN ? relocate_mach_o(source, destination) : relocate_elf(source, destination)
    end
  end

  private

  def command(*args)
    output, errors, status = Open3.capture3(*args)
    raise "#{args.shelljoin} failed:\n#{output}#{errors}" unless status.success?

    output.strip
  end

  def copy_package(package, libraries, headers)
    tool = ENV.fetch('PKG_CONFIG', 'pkg-config')
    libdir = command(tool, '--variable=libdir', package)
    includedir = command(tool, '--variable=includedir', package)
    include_paths = [includedir, *system_include_paths].uniq
    libraries.each do |name|
      filename = "lib#{name}.#{SHARED_EXTENSION}"
      path = File.join(libdir, filename)
      unless File.file?(path)
        cc = Shellwords.split(ENV.fetch('CC', 'cc'))
        path = command(*cc, "-print-file-name=#{filename}")
        unless File.file?(path)
          raise "Cannot locate #{filename} for #{package} in #{libdir} or the compiler library search path"
        end
      end
      copy_library(path, filename)

      archive = "lib#{name}.a"
      directories = ENV.fetch('NAT_STATIC_LIBDIRS', '').split(File::PATH_SEPARATOR) + [libdir, File.dirname(path)]
      source = directories.map { |dir| File.join(dir, archive) }.find { |file| File.file?(file) }
      raise "Cannot locate #{archive} for #{package} in #{directories.join(', ')}" unless source

      FileUtils.cp(source, @native)
    end
    headers.each do |name|
      sources = include_paths.map { |directory| File.join(directory, name) }.select { |path| File.exist?(path) }
      raise "Cannot locate #{name} headers for #{package} in #{include_paths.join(', ')}" if sources.empty?

      sources.reverse_each { |path| FileUtils.cp_r(File.realpath(path), File.join(@native, 'include')) }
    end
  end

  def system_include_paths
    @system_include_paths ||=
      begin
        cc = Shellwords.split(ENV.fetch('CC', 'cc'))
        _, details, status = Open3.capture3({ 'LC_ALL' => 'C' }, *cc, '-v', '-E', '-x', 'c', '-', stdin_data: '')
        raise "Could not list headers using #{cc.shelljoin}:\n#{details}" unless status.success?

        includes = details[/#include <\.\.\.> search starts here:\n(.*?)End of search list\./m, 1].to_s
        includes.lines.map(&:strip).select { |path| File.directory?(path) }
      end
  end

  def compile_rust_extensions
    metadata = File.join(@root, 'build/libnatalie_runtime.rmeta')
    %w[release debug].each do |mode|
      directory = File.join(@native, 'rust', mode)
      FileUtils.mkdir_p(directory)
      flags = Natalie::Compiler::NativeBuild.rust_extension_flags(mode, metadata)
      Dir
        .glob('lib/*.rs')
        .each do |source|
          object = File.join(directory, File.basename(source, '.rs') + '.o')
          command(ENV.fetch('RUSTC', 'rustc'), *flags, source, '-o', object)
        end
    end
  end

  def copy_library(path, alias_name = nil)
    source = File.realpath(path)
    destination =
      @libraries[source] ||= begin
        target = File.join(@native, File.basename(source))
        raise "Two bundled libraries have the same filename: #{target}" if File.exist?(target)

        FileUtils.cp(source, target, preserve: false)
        File.chmod(0o755, target)
        copy_notices(source)
        @images[source] = target
        target
      end
    if alias_name && alias_name != File.basename(destination)
      link = File.join(@native, alias_name)
      File.symlink(File.basename(destination), link) unless File.symlink?(link)
      raise "Conflicting bundled library alias: #{link}" unless File.readlink(link) == File.basename(destination)
    end
    destination
  end

  def copy_notices(source)
    prefix = File.dirname(source, 2)
    notices = Dir.glob(File.join(prefix, '{LICENSE*,COPYING*,NOTICE*}')).select { |path| File.file?(path) }
    if File.executable?('/usr/bin/dpkg-query')
      owners, _, status = Open3.capture3('/usr/bin/dpkg-query', '-S', source)
      if status.success?
        owners.lines.each do |line|
          name = line.split(': ', 2).first.split(':').first
          copyright = File.join('/usr/share/doc', name, 'copyright')
          notices << copyright if File.file?(copyright)
        end
      end
    end
    return if notices.empty?

    directory = File.join(@root, 'licenses', File.basename(source))
    FileUtils.mkdir_p(directory)
    notices.each { |notice| FileUtils.cp(notice, directory) }
  end

  def relative_path(target, directory)
    Pathname.new(target).relative_path_from(Pathname.new(directory)).to_s
  end

  def relocate_elf(source, destination)
    needed = command('patchelf', '--print-needed', source).lines.map(&:strip)
    paths = command('ldd', source).scan(%r{^\s*(\S+)\s+=>\s+(/.*?)\s+\(0x[\da-f]+\)}i).to_h
    flags = []
    needed.each do |name|
      next if SYSTEM_ELF.match?(name)

      path = paths[name] || (name if name.start_with?('/'))
      raise "Cannot locate #{name} required by #{source}" unless path

      library = File.basename(copy_library(path))
      flags.concat(['--replace-needed', name, library]) if name != library
    end
    flags.concat(['--set-soname', File.basename(destination)]) if destination.start_with?("#{@native}/")
    rpath = File.join('$ORIGIN', relative_path(@native, File.dirname(destination)))
    # Debian 12's patchelf 0.14 can corrupt RUNPATH when growing NEEDED
    # entries and the search path in the same invocation.
    command('patchelf', *flags, destination) unless flags.empty?
    command('patchelf', '--set-rpath', rpath, destination)
  end

  def relocate_mach_o(source, destination)
    dependencies =
      command('otool', '-L', source).lines.drop(1).filter_map { |line| line[/^\s+(.+) \(compatibility version/, 1] }
    install_id = command('otool', '-D', source).lines[1]&.strip
    flags = []
    flags.concat(['-id', "@rpath/#{File.basename(destination)}"]) if install_id
    dependencies.each do |name|
      next if name == install_id || name.start_with?('/usr/lib/', '/System/Library/')

      path = macho_dependency(source, name)
      library = copy_library(path)
      replacement = File.join('@loader_path', relative_path(library, File.dirname(destination)))
      flags.concat(['-change', name, replacement])
    end
    unless flags.empty?
      command('install_name_tool', *flags, destination)
      command('codesign', '--force', '--sign', '-', destination)
    end
  end

  def macho_dependency(source, name)
    directory = File.dirname(source)
    case name
    when %r{\A@rpath/}
      suffix = name.delete_prefix('@rpath/')
      rpaths = command('otool', '-l', source).scan(/cmd LC_RPATH\s+cmdsize \d+\s+path (.+?) \(offset \d+\)/).flatten
      candidates =
        rpaths.map { |path| File.join(path.sub(%r{\A@(?:loader_path|executable_path)(?=/|\z)}, directory), suffix) }
      candidates.find { |path| File.file?(path) } || raise("Cannot locate #{name} required by #{source}")
    else
      name.sub(%r{\A@(?:loader_path|executable_path)(?=/|\z)}, directory)
    end
  end
end
