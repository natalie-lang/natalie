require 'digest'
require 'fileutils'
require 'json'
require 'tmpdir'

module Natalie
  class Compiler
    class RubyGemsCache
      DIRECTORY = File.join(Layout::BUILD_DIR, 'rubygems-cache').freeze
      MANIFEST = File.join(DIRECTORY, 'manifest.json').freeze
      ENTRY = File.join(GemResolver::RUBYGEMS_LIB, 'rubygems.rb').freeze
      NATIVE_ENV = %w[CC NAT_CFLAGS CPATH C_INCLUDE_PATH SDKROOT MACOSX_DEPLOYMENT_TARGET NIX_CFLAGS_COMPILE].freeze

      def self.identity(native_key)
        [NATALIE_COMPILER_FINGERPRINT, RUBY_PLATFORM, native_key, NATIVE_ENV.map { |name| ENV[name] }]
      end

      def self.source_digest(path)
        Digest::SHA256.hexdigest(File.binread(path))
      end

      def self.trace(message, **details)
        if (path = ENV['NAT_RUBYGEMS_CACHE_TRACE'])
          message += "\t#{JSON.generate(details)}" unless details.empty?
          File.open(path, 'a') { |file| file.write("#{message}\n") }
        end
        nil
      rescue SystemCallError, JSON::GeneratorError
        nil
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
            'paths' => context.fetch(:archive_paths),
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

      def self.compatible_native_build?(identity)
        NATIVE_ENV
          .zip(identity.last)
          .each do |name, recorded|
            current = ENV[name]
            next if current == recorded
            if name == 'SDKROOT' && recorded && current && File.identical?(recorded, current)
              trace('note: equivalent SDKROOT paths')
              next
            end
            return trace("miss: native environment changed (#{name})")
          end

        require_relative 'backends/llvm_backend/native'
        unless identity[2] == LlvmBackend::Native.new(build: 'release').cache_key
          return trace('miss: LLVM identity changed')
        end

        true
      end

      def self.load
        return trace('miss: compiler fingerprint unavailable') unless defined?(NATALIE_COMPILER_FINGERPRINT)
        return trace('miss: manifest missing', path: MANIFEST) unless File.file?(MANIFEST)

        json = File.binread(MANIFEST)
        json = json.gsub('@NATALIE_ROOT@/') { JSON.generate("#{Layout::ROOT}/")[1...-1] } if Layout::PREFIX
        manifest = JSON.parse(json)
        identity = manifest.fetch('identity')
        return trace('miss: compiler fingerprint changed') unless identity.first == NATALIE_COMPILER_FINGERPRINT
        return trace('miss: platform changed') unless identity[1] == RUBY_PLATFORM

        if Layout::PREFIX && identity.size == 2
          return trace('miss: native flags overridden') if ENV['NAT_CFLAGS']
        else
          return unless compatible_native_build?(identity)
        end

        archive = File.join(DIRECTORY, manifest.fetch('archive'))
        return trace('miss: archive missing', path: archive) unless File.file?(archive)
        manifest
          .fetch('inputs')
          .each do |path, digest|
            unless source_digest(path) == digest
              return trace("miss: input changed (#{File.basename(path).inspect})", path:)
            end
          end

        manifest.merge('archive' => archive)
      rescue SystemCallError, JSON::ParserError, KeyError => error
        trace("miss: could not read archive inputs (#{error.class})")
      end
    end
  end
end
