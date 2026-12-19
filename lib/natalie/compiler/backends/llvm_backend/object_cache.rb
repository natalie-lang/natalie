require 'digest'
require 'fileutils'
require 'json'
require 'shellwords'
require 'tempfile'

module Natalie
  class Compiler
    class LlvmBackend
      # Unlike --build-dir, this cache owns no build inputs. Each link uses
      # private copies, so eviction can never remove another link's objects.
      class ObjectCache
        MAX_BYTES = 5 * 1024**3
        RESERVE = 10 * 1024**3

        def self.directory
          base = ENV['XDG_CACHE_HOME']
          base = File.join(Dir.home, NativeBuild::DARWIN ? 'Library/Caches' : '.cache') unless base&.start_with?('/')
          File.join(base, 'natalie', 'objects')
        end

        def self.open
          directory = self.directory
          FileUtils.mkdir_p(directory, mode: 0o700)
          stat = File.lstat(directory)
          return unless stat.directory? && stat.owned? && (stat.mode & 0o077).zero?

          new(directory)
        rescue SystemCallError, ArgumentError
          nil
        end

        def initialize(directory)
          @directory = directory
          @pending = {}
        end

        def info
          entries = objects
          bytes = entries.sum { |_, stat| stat.size }
          "#{@directory}\n#{entries.size} objects, #{bytes} of #{MAX_BYTES} bytes used, #{RESERVE} bytes reserved for free space"
        end

        def clear
          with_lock(File::LOCK_EX) { objects.each { |path, _| File.unlink(path) } }
        end

        def program_path(key)
          File.join(@directory, "#{key}.run")
        end

        def publish_program(path, output, metadata)
          @pending[path] = output
          publish(header: metadata + "\n")
        end

        def emit(native, source, output)
          @identity ||= Digest::SHA256.hexdigest(JSON.generate(native.cache_key))
          key = Digest::SHA256.hexdigest(@identity + Digest::SHA256.hexdigest(source))
          path = File.join(@directory, "#{key}.o")
          return if restore(path, output)

          native.emit_object(source, output)
          @pending[path] = output
        end

        def publish(header: nil)
          return if @pending.empty?

          with_lock(File::LOCK_EX | File::LOCK_NB) do
            available = available_bytes
            return unless available

            entries = objects
            size = entries.sum { |_, stat| stat.size }
            incoming = @pending.values.sum { |file| File.size(file) } + header.to_s.bytesize
            needed = [size + incoming - MAX_BYTES, RESERVE + incoming - available].max
            if needed > 0
              entries
                .sort_by { |_, stat| stat.mtime }
                .each do |path, stat|
                  File.unlink(path)
                  size -= stat.size
                  needed -= stat.size
                  break if needed <= 0
                end
              available = available_bytes
              return unless available
            end
            budget = [MAX_BYTES - size, available - RESERVE].min
            @pending.each do |path, source|
              bytes = File.size(source) + header.to_s.bytesize
              next if bytes > budget || (!header && File.size?(path))

              Tempfile.create(%w[object- .tmp], @directory) do |file|
                file.binmode
                file.write(header) if header
                file.write(File.binread(source))
                file.close
                File.rename(file.path, path)
              end
              budget -= bytes
            end
          end
        rescue SystemCallError, IOError
          # A read-only or full cache must never fail a successful build.
          nil
        end

        private

        def with_lock(operation)
          File.open(File.join(@directory, 'lock'), File::RDWR | File::CREAT, 0o600) do |lock|
            yield if lock.flock(operation)
          end
        end

        def objects
          Dir
            .children(@directory)
            .filter_map do |name|
              next unless name.match?(/\A[0-9a-f]{64}\.(?:o|run)\z/)
              path = File.join(@directory, name)
              [path, File.stat(path)]
            end
        end

        def available_bytes
          output = `df -Pk #{@directory.shellescape} 2>/dev/null`
          return unless $?.success?
          value = output.lines.last&.split&.at(3)
          value.to_i * 1024 if value&.match?(/\A\d+\z/)
        end

        def restore(path, output)
          return false unless File.size?(path)

          File.utime(Time.now, Time.now, path)
          File.binwrite(output, File.binread(path))
          warn "Reusing native object #{path}" if ENV['NAT_VERBOSE'] == '1'
          true
        rescue SystemCallError, IOError
          false
        end
      end
    end
  end
end
