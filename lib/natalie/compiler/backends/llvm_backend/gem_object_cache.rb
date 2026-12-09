require 'digest'
require 'fileutils'
require 'json'
require 'tempfile'

module Natalie
  class Compiler
    class LlvmBackend
      class GemObjectCache
        ABI_DIRECTORY = /\Av\d+-[0-9a-f]{64}\z/

        def initialize(build, &native_key)
          @build = build
          @native_key = native_key
          @repositories =
            [
              ENV.fetch('GEM_HOME', File.join(NativeBuild::ROOT_DIR, '.gem')),
              *ENV.fetch('GEM_PATH', '').split(File::PATH_SEPARATOR),
            ].reject(&:empty?).map { |path| File.realpath(path) if File.directory?(path) }.compact.uniq
          @manifests = {}
        end

        def available?
          defined?(NATALIE_COMPILER_FINGERPRINT) &&
            @repositories.any? { |repository| File.directory?(target_dir(repository)) }
        end

        def snapshot(files)
          files.each_with_object({}) do |(path, file), objects|
            if (cached = fetch(path, file.instructions, files))
              objects[path] = cached
            end
          end
        end

        def publish(gem_dir)
          unless defined?(NATALIE_COMPILER_FINGERPRINT)
            raise CompileError, 'Gem precompilation requires a bootstrapped Natalie compiler'
          end
          gem_dir = File.realpath(gem_dir)
          target = target_dir(File.dirname(File.dirname(gem_dir)))
          FileUtils.mkdir_p(target)
          Tempfile.create('build-', target) do |temporary|
            staged = "#{temporary.path}.dir"
            Dir.mkdir(staged, 0o700)
            objects = File.join(staged, 'objects')
            FileUtils.mkdir_p(objects)
            manifest = yield gem_dir, objects
            return if manifest.empty?
            File.binwrite(File.join(staged, 'manifest.json'), JSON.generate(manifest))

            File.open(File.join(target, 'lock'), File::RDWR | File::CREAT) do |lock|
              lock.flock(File::LOCK_EX)
              current = File.join(target, abi)
              FileUtils.mkdir_p(current)
              destination = File.join(current, File.basename(gem_dir))
              FileUtils.rm_rf(destination)
              File.rename(staged, destination)
              File.utime(Time.now, Time.now, current)
              prune(target, current)
            end
          ensure
            FileUtils.rm_rf(staged) if staged && File.directory?(staged)
          end
        end

        def key(path, instructions)
          # Pass 1 has already resolved loads, expanded macros and applied
          # compile-time side effects. The remaining passes work per file.
          Digest::SHA256.hexdigest(Marshal.dump([File.binread(path), instructions.to_a]))
        rescue SystemCallError, TypeError, ArgumentError
          nil
        end

        private

        def fetch(path, instructions, required_files)
          repository = @repositories.find { |home| path.start_with?("#{File.join(home, 'gems')}#{File::SEPARATOR}") }
          return unless repository && File.directory?(target_dir(repository))
          name =
            path.delete_prefix("#{File.join(repository, 'gems')}#{File::SEPARATOR}").split(File::SEPARATOR, 2).first
          directory = File.join(target_dir(repository), abi, name)
          manifest =
            @manifests.fetch(directory) { @manifests[directory] = read_manifest(File.join(directory, 'manifest.json')) }
          id = Units.id(path)
          entry = manifest[id]
          return unless entry.is_a?(Hash) && (expected = key(path, instructions)) && entry['key'] == expected

          dependencies = entry['dependencies']
          return unless dependencies.is_a?(Array) && dependencies.all? { |dependency| required_files.key?(dependency) }
          object = File.binread(File.join(directory, 'objects', "#{id}.o"))
          return unless Digest::SHA256.hexdigest(object) == entry['object']
          [object, dependencies]
        rescue SystemCallError
          nil
        end

        def read_manifest(path)
          data = JSON.parse(File.binread(path))
          data.is_a?(Hash) ? data : {}
        rescue SystemCallError, JSON::ParserError
          {}
        end

        def target_dir(repository)
          File.join(repository, 'natalie', RUBY_PLATFORM)
        end

        def abi
          @abi ||=
            begin
              runtime =
                %W[
                  #{NativeBuild::BUILD_DIR}/libnatalie.a
                  #{NativeBuild::BUILD_DIR}/libnatalie_base.#{NativeBuild::DL_EXT}
                ].filter_map { |path| Digest::SHA256.hexdigest(File.binread(path)) if File.file?(path) }
              fingerprint = [NATALIE_COMPILER_FINGERPRINT, @build, runtime, @native_key.call]
              "v1-#{Digest::SHA256.hexdigest(Marshal.dump(fingerprint))}"
            end
        end

        def prune(target, current)
          previous = Dir.children(target).grep(ABI_DIRECTORY).map { |name| File.join(target, name) }
          previous.select! { |path| path != current && File.directory?(path) && !File.symlink?(path) }
          previous.sort_by { |path| File.mtime(path) }.reverse.drop(1).each { |path| FileUtils.rm_rf(path) }
        end
      end
    end
  end
end
