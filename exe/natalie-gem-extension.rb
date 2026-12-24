# frozen_string_literal: true

require 'digest'
require 'fileutils'
require 'rbconfig'
require 'rubygems'
require 'rubygems/ext'
require 'shellwords'

module NatalieGemExtension
  class Builder < Gem::Ext::Builder
    def self.build(
      extension,
      dest_path,
      results,
      args,
      _lib_dir,
      extension_dir,
      target_rbconfig,
      n_jobs:,
      requires: [],
      initializer_key: extension_dir,
      link_directory: extension_dir
    )
      flags =
        if RUBY_ENGINE == 'natalie'
          %w[-r rubygems/natalie_executable]
        else
          ['-r', File.expand_path('natalie-gem-mkmf.rb', __dir__)]
        end
      # RubyGems derives a checkout load path from the compiled builder's
      # __dir__. Installed compilers already know their own RubyGems path.
      command = RUBY_ENGINE == 'natalie' && RbConfig::NATALIE_INSTALL_PREFIX ? [RbConfig.ruby] : ruby
      run(command + [*flags, File.basename(extension), *args], results, 'extconf', extension_dir) do
        log = File.join(extension_dir, 'mkmf.log')
        FileUtils.mv(log, dest_path) if File.file?(log)
      end

      initializer = "nat_gem_init_#{Digest::SHA256.hexdigest(initializer_key)}"
      Dir.chdir(extension_dir) do
        return results unless File.file?('Makefile')

        makefile_text = File.read('Makefile')
        unless makefile_text.match?(/^TARGET\s*=[ \t]*\S/)
          # Some gems build a library for FFI in extconf and use a custom Makefile.
          make(dest_path, results, extension_dir, dest_path, target_rbconfig:, n_jobs:)
          return results
        end

        File.write('Makefile', makefile_text.sub(/^ruby_headers =.*$/, 'ruby_headers ='))
        File.open('Makefile', 'a') { |makefile| makefile.puts <<~MAKE }
            CPPFLAGS += -DInit_$(TARGET_NAME)=#{initializer}

            natalie-extension: $(OBJS)
            \t$(AR) rcs natalie-extension.a $(OBJS)
            \t@printf '%s\\n' "$(target_prefix)/$(TARGET)" '$(LIBPATH) $(LOCAL_LIBS) $(LIBS)' > natalie-extension.info
          MAKE
        begin
          make(dest_path, results, extension_dir, dest_path, %w[clean natalie-extension], target_rbconfig:, n_jobs:)
          feature, flags = File.readlines('natalie-extension.info', chomp: true)
          unless %r{\A(?:/[a-zA-Z0-9_-]+)+\z}.match?(feature)
            raise Gem::InstallError, "Invalid native extension target #{feature.inspect}"
          end
          prefix = File.join(dest_path, feature.delete_prefix('/'))
          FileUtils.mkdir_p(File.dirname(prefix))
          FileUtils.mv('natalie-extension.a', "#{prefix}.a")
          declaration = "archive #{File.basename(prefix)}.a\ninitializer #{initializer}\n"
          dependencies = requires
          if File.file?('natalie.requires')
            declared =
              File.readlines('natalie.requires').map(&:strip).reject { |line| line.empty? || line.start_with?('#') }
            dependencies += declared
          end
          dependencies.uniq.each { |dependency| declaration << "require #{dependency}\n" }
          link_flags =
            Shellwords
              .split(flags)
              .filter_map do |flag|
                next if flag == "-L#{RbConfig::CONFIG['libdir']}"
                flag.start_with?('-L') ? "-L#{File.expand_path(flag.delete_prefix('-L'), link_directory)}" : flag
              end
          declaration << "link #{link_flags.shelljoin}\n" unless link_flags.empty?
          File.write("#{prefix}.natext", declaration)
        ensure
          FileUtils.rm_f(%w[natalie-extension.a natalie-extension.info])
        end
      end
      results
    end
  end

  def builder_for(extension)
    builder = super
    builder == Gem::Ext::ExtConfBuilder && !@target_rbconfig.path ? Builder : builder
  end
end

if $PROGRAM_NAME == __FILE__
  extension_dir, dest, initializer_key, link_directory, *requires = ARGV
  args = Shellwords.split(ENV.fetch('NAT_GEM_BUILD_ARGS', ''))
  results = []
  begin
    NatalieGemExtension::Builder.build(
      'extconf.rb',
      File.expand_path(dest),
      results,
      args,
      nil,
      File.expand_path(extension_dir),
      Gem.target_rbconfig,
      n_jobs: nil,
      requires:,
      initializer_key:,
      link_directory: File.expand_path(link_directory),
    )
  rescue Gem::InstallError
    warn results.join("\n")
    raise
  end
end
