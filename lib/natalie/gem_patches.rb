require 'json'
require 'tempfile'

module Natalie
  module GemPatches
    SOURCE = 'https://raw.githubusercontent.com/natalie-lang/gem-patches/refs/heads/master'.freeze
    INDEX_LOCK = Mutex.new

    module Installer
      def extract_files
        super
        GemPatches.apply(spec, gem_dir) if spec.platform == Gem::Platform::RUBY
      end
    end

    def self.apply(spec, gem_dir)
      return if spec.version.prerelease?

      patches = index.dig(spec.name, 'patches')
      return unless patches

      engine = Gem::Version.new(RUBY_ENGINE_VERSION)
      eligible =
        patches.select do |patch|
          !patch.key?('natalie') || Gem::Requirement.new(patch.fetch('natalie')).satisfied_by?(engine)
        end
      matches = eligible.select { |patch| Gem::Requirement.new(patch.fetch('versions')).satisfied_by?(spec.version) }
      tentative = matches.empty?
      if tentative
        matches =
          eligible
            .select do |patch|
              patch.key?('possible_versions') &&
                Gem::Requirement.new(patch.fetch('possible_versions')).satisfied_by?(spec.version)
            end
            .uniq { |patch| patch.fetch('file') }
      end
      return if matches.empty?
      raise Gem::InstallError, "Multiple patches for #{spec.full_name} on Natalie #{engine}" if matches.size > 1

      filename = matches.first.fetch('file')
      unless filename.is_a?(String) && filename.match?(/\A[\w-][\w.-]*\.patch\z/)
        raise Gem::InstallError, "Invalid Natalie patch filename for #{spec.full_name}: #{filename.inspect}"
      end

      Tempfile.create('natalie-gem-patch') do |patch|
        unless download("patches/#{filename}", patch.path)
          warn "Could not download the Natalie patch for #{spec.full_name}"
          return
        end

        args = ['patch', '-u', '-f', '-F', '0', '-p1', '-i', patch.path]
        unless system(*args, '--dry-run', '-s', chdir: gem_dir)
          if tentative
            warn "Patch #{filename} did not apply to #{spec.full_name}, continuing without it"
            return
          end
          raise Gem::InstallError, "Could not patch #{spec.full_name}"
        end
        raise Gem::InstallError, "Could not patch #{spec.full_name}" unless system(*args, chdir: gem_dir)
      end
    end

    def self.index
      INDEX_LOCK.synchronize do
        @index ||=
          Tempfile.create('natalie-gem-patches') do |file|
            if download('index.json', file.path)
              JSON.parse(File.binread(file.path))
            else
              warn 'Could not download the Natalie gem patch index'
              {}
            end
          end
      rescue JSON::ParserError => error
        warn "Could not read the Natalie gem patch index: #{error.message}"
        @index = {}
      end
    end

    def self.download(path, destination)
      system(
        'curl',
        '-q',
        '--fail',
        '--silent',
        '--show-error',
        '--connect-timeout',
        '5',
        '--max-time',
        '15',
        '--output',
        destination,
        "#{SOURCE}/#{path}",
      )
    end

    private_class_method :index, :download
  end
end
