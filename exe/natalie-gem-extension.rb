# frozen_string_literal: true

require 'digest'
require 'fileutils'
require 'rbconfig'
require 'rubygems/ext'
require 'shellwords'
require_relative '../lib/natalie/gem_extensions'

module NatalieGemExtension
  class Builder < Gem::Ext::Builder
    def self.build(extension, dest_path, results, args, _lib_dir, extension_dir, target_rbconfig, n_jobs:)
      preload = File.expand_path('natalie-gem-mkmf.rb', __dir__)
      run(ruby + ['-r', preload, File.basename(extension), *args], results, 'extconf', extension_dir) do
        log = File.join(extension_dir, 'mkmf.log')
        FileUtils.mv(log, dest_path) if File.file?(log)
      end

      initializer = "nat_gem_init_#{Digest::SHA256.hexdigest(extension_dir)}"
      Dir.chdir(extension_dir) do
        return results unless File.file?('Makefile')
        makefile_text = File.read('Makefile').sub(/^ruby_headers =.*$/, 'ruby_headers =')
        File.write('Makefile', makefile_text)
        File.open('Makefile', 'a') { |makefile| makefile.puts <<~MAKE }
            CPPFLAGS += -DInit_$(TARGET_NAME)=#{initializer}

            natalie-extension: $(OBJS)
            \t$(AR) rcs natalie-extension.a $(OBJS)
            \t@printf '%s\\n' "$(target_prefix)/$(TARGET)" '$(LIBPATH) $(LOCAL_LIBS) $(LIBS)' > natalie-extension.info
          MAKE
        begin
          make(dest_path, results, extension_dir, nil, %w[clean natalie-extension], target_rbconfig:, n_jobs:)
          feature, flags = File.readlines('natalie-extension.info', chomp: true)
          unless %r{\A(?:/[a-zA-Z0-9_-]+)+\z}.match?(feature)
            raise Gem::InstallError, "Invalid native extension target #{feature.inspect}"
          end
          prefix = File.join(dest_path, feature.delete_prefix('/'))
          FileUtils.mkdir_p(File.dirname(prefix))
          FileUtils.mv('natalie-extension.a', "#{prefix}.a")
          declaration = "archive #{File.basename(prefix)}.a\ninitializer #{initializer}\n"
          link_flags =
            Shellwords
              .split(flags)
              .filter_map do |flag|
                next if flag == "-L#{RbConfig::CONFIG['libdir']}"
                flag.start_with?('-L') ? "-L#{File.expand_path(flag.delete_prefix('-L'), extension_dir)}" : flag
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

Gem::Ext::Builder.prepend(NatalieGemExtension)
