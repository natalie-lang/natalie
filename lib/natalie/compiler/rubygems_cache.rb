require 'digest'
require 'fileutils'
require 'json'
require 'tmpdir'

module Natalie
  class Compiler
    class RubyGemsCache
      DIRECTORY = File.join(GemResolver::ROOT, 'build/rubygems-cache').freeze
      MANIFEST = File.join(DIRECTORY, 'manifest.json').freeze
      ENTRY = File.join(GemResolver::RUBYGEMS_LIB, 'rubygems.rb').freeze
      NATIVE_ENV = %w[CC NAT_CFLAGS CPATH C_INCLUDE_PATH SDKROOT MACOSX_DEPLOYMENT_TARGET NIX_CFLAGS_COMPILE].freeze

      def self.identity(native_key)
        [NATALIE_COMPILER_FINGERPRINT, RUBY_PLATFORM, native_key, NATIVE_ENV.map { |name| ENV[name] }]
      end

      def self.source_digest(path)
        Digest::SHA256.hexdigest(File.binread(path))
      end

      def self.publish(context, objects, native_key)
        if context[:rubygems_cache_changes_load_path]
          raise CompileError, 'Precompiling RubyGems does not support compile-time changes to the load path'
        end
        files = context.fetch(:required_ruby_files).keys
        paths = files.select { |path| path.start_with?(GemResolver::RUBYGEMS_LIB + File::SEPARATOR) }
        inputs = files + context.fetch(:required_c_files) + context.fetch(:required_rust_files).keys
        inputs.concat(context.fetch(:required_c_extensions).values.map(&:first))
        archives = context.fetch(:required_c_archives)
        inputs.concat(archives.keys)
        digests = inputs.uniq.to_h { |path| [path, source_digest(path)] }
        unless context.fetch(:rubygems_source_digests).all? { |path, digest| digests[path] == digest }
          raise CompileError, 'A RubyGems source file changed while building the archive'
        end
        FileUtils.mkdir_p(DIRECTORY)
        Dir.mktmpdir('archive-', DIRECTORY) do |staging|
          archive = File.join(staging, 'rubygems.a')
          unless system(ENV.fetch('AR', 'ar'), 'rcs', archive, *objects)
            raise CompileError, 'Could not archive the shipped RubyGems objects'
          end
          name = "rubygems-#{source_digest(archive)}.a"
          manifest = {
            'identity' => identity(native_key),
            'archive' => name,
            'files' => paths,
            'inputs' => digests,
            'lookups' => context.fetch(:rubygems_feature_lookups).uniq,
            'resolutions' => context.fetch(:rubygems_resolution_log),
            'archives' => archives,
            'flags' => context.fetch(:ld_flags),
          }
          metadata = File.join(staging, 'manifest.json')
          File.binwrite(metadata, JSON.generate(manifest))
          File.open(File.join(DIRECTORY, 'lock'), File::RDWR | File::CREAT) do |lock|
            lock.flock(File::LOCK_EX)
            File.rename(archive, File.join(DIRECTORY, name))
            File.rename(metadata, MANIFEST)
            old = Dir.glob(File.join(DIRECTORY, 'rubygems-*.a')).reject { |path| File.basename(path) == name }
            old.sort_by { |path| File.mtime(path) }.reverse.drop(1).each { |path| File.unlink(path) }
          end
        end
      end

      def self.load
        return unless defined?(NATALIE_COMPILER_FINGERPRINT) && File.file?(MANIFEST)

        manifest = JSON.parse(File.binread(MANIFEST))
        identity = manifest.fetch('identity')
        return unless identity.first == NATALIE_COMPILER_FINGERPRINT && identity[1] == RUBY_PLATFORM
        return unless identity.last == NATIVE_ENV.map { |name| ENV[name] }
        require_relative 'backends/llvm_backend/native'
        return unless identity[2] == LlvmBackend::Native.new(build: 'release').cache_key

        archive = File.join(DIRECTORY, manifest.fetch('archive'))
        return unless File.file?(archive)
        return unless manifest.fetch('inputs').all? { |path, digest| source_digest(path) == digest }

        manifest.merge('archive' => archive)
      rescue SystemCallError, JSON::ParserError, KeyError
        nil
      end
    end
  end
end
