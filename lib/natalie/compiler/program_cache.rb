require_relative 'backends/llvm_backend/object_cache'

module Natalie
  class Compiler
    # A cache hit still runs the CLI launcher. In particular the application
    # receives a fresh eval directory and the arguments of this invocation.
    class ProgramCache
      ENV_KEYS = %w[
        CC
        PATH
        NAT_LLVM_LIBRARY
        NAT_CFLAGS
        SDKROOT
        MACOSX_DEPLOYMENT_TARGET
        CPATH
        C_INCLUDE_PATH
        LIBRARY_PATH
        NIX_CFLAGS_COMPILE
        NIX_LDFLAGS
        GEM_HOME
        GEM_PATH
        XDG_DATA_HOME
        HOME
      ].freeze

      def self.for(compiler, source, eval_layout: nil)
        return unless Layout::PREFIX && defined?(NATALIE_COMPILER_FINGERPRINT)
        return unless compiler.build == 'release' && !compiler.debug && !compiler.build_dir
        if ENV['NAT_NO_CACHE'] == '1' || ENV['NAT_RUBYGEMS_CACHE_TRACE'] || ENV['NAT_LD_FLAGS'] || ENV['NAT_CFLAGS']
          return
        end
        return if compiler.options.values_at(:profile, :print_objects, :keep_source, :log_load_error).any?

        store = LlvmBackend::ObjectCache.open
        return unless store

        identity = [
          NATALIE_COMPILER_FINGERPRINT,
          RUBY_PLATFORM,
          Layout::ROOT,
          Dir.pwd,
          compiler.options,
          compiler.load_path,
          source,
          eval_layout,
          ENV_KEYS.map { |name| ENV[name] },
        ]
        new(store, Digest::SHA256.hexdigest(Marshal.dump(identity)))
      rescue SystemCallError, TypeError, ArgumentError
        nil
      end

      attr_reader :inputs, :probes

      def initialize(store, key)
        @store = store
        @path = store.program_path(key)
        @inputs = {}
        @probes = {}
        @resolution_logs = []
        @bundle_cache = {}
      end

      # Macro helpers have their own gem locks but contribute dependencies
      # to the program that embeds their expansion.
      def gem_resolver
        log = []
        @resolution_logs << log
        GemResolver.new(resolution_log: log, bundle_cache: @bundle_cache)
      end

      def bypass!
        @bypass = true
      end

      def record(path, source)
        @inputs[path] = Digest::SHA256.hexdigest(source)
      end

      def restore(output, locals: nil)
        return false unless File.file?(@path)

        File.open(@path, 'rb') do |file|
          metadata = JSON.parse(file.gets)
          return false unless metadata.fetch('probes').all? { |path, found| File.file?(path) == found }
          unless metadata.fetch('inputs').all? { |path, digest| RubyGemsCache.source_digest(path) == digest }
            return false
          end
          return false unless metadata.fetch('resolution_logs').all? { |log| resolutions_match?(log) }

          bytes = file.read
          return false unless Digest::SHA256.hexdigest(bytes) == metadata.fetch('digest')

          File.utime(Time.now, Time.now, @path)
          File.binwrite(output, bytes)
          File.chmod(0o700, output) unless locals
          File.write(locals, '') if locals && metadata['new_locals']
          warn "Reusing linked program #{@path}" if ENV['NAT_VERBOSE'] == '1'
          true
        end
      rescue SystemCallError, IOError, JSON::ParserError, KeyError, TypeError, ArgumentError
        false
      end

      def record_native_inputs(context)
        return bypass! unless context[:required_c_extensions].empty?
        paths = context[:required_c_files] + context[:required_rust_files].keys + context[:required_c_archives].keys
        return bypass! unless paths.all? { |path| path.start_with?("#{Layout::ROOT}/") }
        paths << context[:rubygems_archive] if context[:rubygems_archive]
        paths.each { |path| @inputs[path] ||= RubyGemsCache.source_digest(path) }
      rescue SystemCallError, IOError
        bypass!
      end

      def publish(output, context, locals: nil)
        record_native_inputs(context)
        return if @bypass
        metadata = {
          inputs: @inputs,
          probes: @probes,
          resolution_logs: @resolution_logs,
          digest: RubyGemsCache.source_digest(output),
          new_locals: locals && File.exist?(locals),
        }
        @store.publish_program(@path, output, JSON.generate(metadata))
      rescue SystemCallError, IOError, JSON::GeneratorError
        nil
      end

      private

      def resolutions_match?(resolutions)
        return true if resolutions.empty?
        resolver = GemResolver.new(bundle_cache: @bundle_cache)
        resolver.replay(resolutions)
      ensure
        resolver&.close
      end
    end
  end
end
