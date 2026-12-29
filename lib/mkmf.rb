require 'rbconfig'
require 'shellwords'
require 'tmpdir'

class String
  def funcall_style
    end_with?(')') ? dup : "#{self}()"
  end

  def tr_cpp
    strip.upcase.tr_s('^A-Z0-9_*', '_').tr_s('*', 'P')
  end
end

module MakeMakefile
  ROOT = File.expand_path('..', __dir__).freeze
  CONFIG = RbConfig::CONFIG
  HEADERS = File.join(ROOT, 'include/natalie/cext').freeze
  CC = ENV.fetch('CC', 'cc')
  SOURCE_SUFFIXES = %w[c cc cpp cxx].freeze

  def message(format, *arguments)
    printf(format, *arguments)
    $stdout.flush
  end

  def checking_for(description, format = nil)
    print "checking for #{description}... "
    result = yield
    puts(format ? format % result : (result ? 'yes' : 'no'))
    result
  end

  def arg_config(option, default = nil)
    $arg_config << [option, default]
    option = option.tr('_', '-')
    ARGV.reverse_each do |argument|
      key, value = argument.split('=', 2)
      return value || true if key&.tr('_', '-') == option
    end
    return yield(option) if !default && block_given?

    default
  end

  def checking_message(target, place = nil, opt = nil)
    description = target.to_s.dup
    place = Array(place).join(',')
    options = Array(opt).join(',')
    description << " in #{place}" unless place.empty?
    description << " with #{options}" unless options.empty?
    description
  end

  def with_config(name, default = nil, &block)
    name = name.sub(/^--with[-_]/, '')
    config_option("--with-#{name}", "--without-#{name}") { block ? block.call(name, default) : default }
  end

  def enable_config(name, default = nil, &block)
    config_option("--enable-#{name}", "--disable-#{name}") { block ? block.call(name, default) : default }
  end

  def dir_config(name, default_include = nil, default_lib = nil)
    directory = with_config("#{name}-dir")
    if directory.is_a?(String)
      default_include ||= File.join(directory, 'include')
      default_lib ||= File.join(directory, 'lib')
    end
    includes = config_paths(with_config("#{name}-include", default_include))
    libraries = config_paths(with_config("#{name}-lib", default_lib))
    includes.each { |path| $INCFLAGS += " -I#{path.shellescape}" }
    $LIBPATH |= libraries
    [includes.join(File::PATH_SEPARATOR), libraries.join(File::PATH_SEPARATOR)]
  end

  def config_string(key, config = CONFIG)
    value = config[key]
    value && !value.empty? && block_given? ? yield(value) : value
  end
  module_function :config_string

  def xpopen(command, *mode, &block)
    command = command.shelljoin if command.is_a?(Array)
    IO.popen(command, *mode, &block)
  end

  def pkg_config(package, option = nil)
    tool = ENV.fetch('PKG_CONFIG', 'pkg-config')
    query = ->(flag) do
      result = `#{[tool, flag, package].shelljoin} 2>>mkmf.log`
      result.strip if $?.success?
    end
    return query.call("--#{option.to_s.delete_prefix('--')}") if option

    cflags = query.call('--cflags')
    ldflags = query.call('--libs-only-L')
    libs = query.call('--libs-only-l')
    return unless cflags && ldflags && libs

    $CFLAGS += " #{cflags}"
    $LDFLAGS += " #{ldflags} #{query.call('--libs-only-other')}"
    $libs = "#{libs} #{$libs}"
    [cflags, ldflags, libs]
  end

  def try_compile(source, flags = '', &block)
    source = block.call(source) if block
    probe(source, flags, :compile)
  end

  def try_cpp(source, flags = '', &block)
    source = block.call(source) if block
    probe(source, flags, :preprocess)
  end

  def try_link(source, flags = '')
    probe(source, flags, :link)
  end

  def try_run(source, flags = '')
    probe(source, flags, :run)
  end

  def append_cflags(flags, werror: true)
    Array(flags).each do |flag|
      checking_for("whether #{flag} is accepted as CFLAGS") do
        accepted = try_compile('int main(void) { return 0; }', werror ? "-Werror #{flag}" : flag)
        $CFLAGS << " #{flag}" if accepted
        accepted
      end
    end
  end

  def append_ldflags(flags, werror: false)
    Array(flags).each do |flag|
      checking_for("whether #{flag} is accepted as LDFLAGS") do
        accepted = try_link('int main(void) { return 0; }', werror ? "-Werror #{flag}" : flag)
        $LDFLAGS << " #{flag}" if accepted
        accepted
      end
    end
  end

  def append_cppflags(flags, werror: true)
    Array(flags).each do |flag|
      checking_for("whether #{flag} is accepted as CPPFLAGS") do
        accepted = try_compile('int main(void) { return 0; }', werror ? "-Werror #{flag}" : flag)
        $CPPFLAGS << " #{flag}" if accepted
        accepted
      end
    end
  end

  def have_const(constant, headers = nil, flags = '', &block)
    constant, type = Array(constant)
    checking_for(checking_message(constant, headers, flags)) do
      assignment = type ? constant : "(int)(#{constant})"
      found = try_compile("#{includes(headers)}\n#{type || 'int'} conftest_value = #{assignment};", flags, &block)
      $defs << "-DHAVE_CONST_#{constant.tr_cpp}" if found
      found
    end
  end

  def have_header(header, headers = nil, flags = '')
    checking_for("#{header}") do
      found = try_compile("#{includes(headers)}\n#include <#{header}>", flags)
      $defs << "-DHAVE_#{header.tr('^a-zA-Z0-9', '_').upcase}" if found
      found
    end
  end

  def have_macro(name, headers = nil, flags = '')
    checking_for("#{name}") do
      try_compile("#{includes(headers)}\n#ifndef #{name}\n#error #{name} is unavailable\n#endif", flags)
    end
  end

  def have_type(name, headers = nil, flags = '')
    checking_for("#{name}") do
      found = try_compile("#{includes(headers)}\nstatic #{name} *probe;", flags)
      $defs << "-DHAVE_TYPE_#{name.tr('^a-zA-Z0-9', '_').upcase}" if found
      found
    end
  end

  def have_func(name, headers = nil, flags = '')
    name = name.delete_suffix('()')
    checking_for("#{name}()") do
      if name.start_with?('rb_')
        runtime = File.join(ROOT, 'build/libnatalie.a')
        flags = "#{flags} #{runtime.shellescape} -lm"
      end
      found = link_function(name, headers, flags)
      $defs << "-DHAVE_#{name.partition('(').first.upcase}" if found
      found
    end
  end

  def have_library(library, function = nil, headers = nil, flags = '')
    function = function.delete_suffix('()') if function
    checking_for(function ? "#{function}() in -l#{library}" : "-l#{library}") do
      found = link_function(function, headers, "#{flags} -l#{library.shellescape}")
      $libs = "-l#{library.shellescape} #{$libs}" if found
      found
    end
  end

  def find_header(header, *paths)
    return true if have_header(header)
    paths.any? do |dir|
      flag = "-I#{dir.shellescape}"
      found = have_header(header, nil, flag)
      $INCFLAGS += " #{flag}" if found
      found
    end
  end

  def find_library(library, function, *paths)
    return true if have_library(library, function)
    paths.any? do |dir|
      flag = "-L#{dir.shellescape}"
      found = have_library(library, function, nil, flag)
      $LIBPATH |= [dir] if found
      found
    end
  end

  def create_header(name = 'extconf.h')
    File.write(
      name,
      $defs
        .filter_map do |flag|
          next unless flag.start_with?('-D')
          macro, value = flag.delete_prefix('-D').split('=', 2)
          "#define #{macro} #{value || 1}\n"
        end
        .join,
    )
    $defs.clear
    name
  end

  def create_makefile(target, source_dir = '.')
    source_dir ||= '.'
    name = File.basename(target)
    target_prefix = File.dirname("/#{target}")
    target_prefix = '' if target_prefix == '/'
    sources = $srcs || SOURCE_SUFFIXES.flat_map { |suffix| Dir.glob("*.#{suffix}", base: source_dir) }
    objects = $objs || sources.map { |source| File.basename(source, File.extname(source)) + '.o' }
    rules =
      SOURCE_SUFFIXES.map do |suffix|
        compiler = suffix == 'c' ? '$(CC) $(CFLAGS)' : '$(CXX) $(CXXFLAGS)'
        "%.o: %.#{suffix}\n\t#{compiler} $(CPPFLAGS) $(INCFLAGS) -c $< -o $@\n"
      end
    puts 'creating Makefile'
    makefile = <<~MAKE
      CC = #{CC}
      CXX = #{ENV.fetch('CXX', 'c++')}
      AR = #{ENV.fetch('AR', 'ar')}
      CFLAGS = #{CONFIG['optflags']} #{$CFLAGS}
      CXXFLAGS = #{$CXXFLAGS}
      CPPFLAGS = #{$CPPFLAGS} #{$defs.shelljoin}
      INCFLAGS = #{$INCFLAGS}
      LDFLAGS = #{$LDFLAGS}
      LOCAL_LIBS = #{$LOCAL_LIBS}
      LIBS = #{$LDFLAGS} #{$libs}
      LIBPATH = #{library_paths.shelljoin}
      srcdir = #{source_dir}
      VPATH = #{[source_dir, *$VPATH].join(File::PATH_SEPARATOR)}
      TARGET = #{name}
      TARGET_NAME = #{name.tr('-', '_')}
      target_prefix = #{target_prefix}
      OBJS = #{objects.join(' ')}

      all: natalie-extension

      clean:
      \trm -f $(OBJS) natalie-extension.a natalie-extension.info

      #{rules.join("\n")}
      #{install_file_rules(source_dir)}
    MAKE
    if block_given?
      lines = makefile.lines
      yield lines
      makefile = lines.join
    end
    File.write('Makefile', makefile)
    true
  end

  private

  def install_file_rules(source_dir)
    return '' if $INSTALLFILES.empty?

    target = '$(sitelibdir)$(target_prefix)'
    files =
      $INSTALLFILES.flat_map do |pattern, directory, prefix|
        base = pattern.start_with?('./') ? '.' : source_dir
        directory =
          directory.sub(/\A\$\((?:rubylibdir|sitelibdir|vendorlibdir|rubyarchdir|sitearchdir|vendorarchdir)\)/i) do
            target
          end
        Dir
          .glob(pattern.delete_prefix('./'), base:)
          .filter_map do |file|
            source = File.join(base, file)
            next unless File.file?(source)

            subdir = File.dirname(file)
            subdir = subdir.delete_prefix("#{prefix}/") if prefix
            subdir = '.' if subdir == prefix
            destination = subdir == '.' ? directory : File.join(directory, subdir)
            "\tmkdir -p \"#{destination}\"\n\tcp #{source.shellescape} \"#{destination}/\""
          end
      end
    <<~MAKE
      .PHONY: natalie-install-files
      natalie-extension: natalie-install-files
      natalie-install-files:
      #{files.join("\n")}
    MAKE
  end

  def cpp_include(headers)
    Array(headers).map { |header| "#include <#{header}>\n" }.join
  end

  def config_option(on, off)
    ARGV.reverse_each do |arg|
      return false if arg == off
      return true if arg == on
      return arg.delete_prefix("#{on}=") if arg.start_with?("#{on}=")
    end
    yield
  end

  def config_paths(value)
    value.is_a?(String) ? value.split(File::PATH_SEPARATOR) : []
  end

  def includes(headers)
    cpp_include(['ruby.h', *Array(headers)])
  end

  def link_function(name, headers, flags)
    return try_link('int main(void) { return 0; }', flags) unless name

    try_link(function_probe(name, headers), flags) ||
      (!name.end_with?(')') && try_link(function_probe(name, headers, declare: true), flags))
  end

  def function_probe(name, headers, declare: false)
    return "#{includes(headers)}\nint main(void) { #{name}; return 0; }" if name.end_with?(')')

    <<~C
      #{includes(headers)}
      #{declare ? "extern void #{name}(void);" : ''}
      int main(void) {
        void (*volatile probe)(void) = (void (*)(void))#{name};
        return probe == 0;
      }
    C
  end

  def library_paths
    $LIBPATH.map { |path| "-L#{path}" }
  end

  def probe(source, flags, mode)
    Dir.mktmpdir('natalie-mkmf-') do |dir|
      input = File.join(dir, 'conftest.c')
      output = File.join(dir, 'conftest')
      File.write(input, source)
      command = [*Shellwords.split(CC), *Shellwords.split([$CPPFLAGS, $CFLAGS, $INCFLAGS].join(' ')), *$defs]
      case mode
      when :compile, :preprocess
        command.concat([mode == :compile ? '-c' : '-E', input, *Shellwords.split(flags)])
      else
        command.concat([input, *library_paths, *Shellwords.split([flags, $LDFLAGS, $LOCAL_LIBS, $libs].join(' '))])
      end
      command.concat(['-o', output])
      File.open('mkmf.log', 'a') do |log|
        log.puts(command.shelljoin, source)
        built = system(*command, out: log, err: log)
        built && (mode != :run || system(output, out: log, err: log))
      end
    end
  end
end

$CFLAGS = "-fPIC #{ENV['CFLAGS']}"
$CXXFLAGS = "-fPIC #{ENV['CXXFLAGS']}"
$CPPFLAGS = ENV.fetch('CPPFLAGS', '')
$LDFLAGS = ENV.fetch('LDFLAGS', '')
$INCFLAGS = "-I. -I#{MakeMakefile::HEADERS.shellescape} -I#{MakeMakefile::ROOT.shellescape}/build/onigmo/include"
$LOCAL_LIBS = ''
$libs = ''
$LIBPATH = []
$LIBEXT = MakeMakefile::CONFIG.fetch('LIBEXT')
$INSTALLFILES = []
$VPATH = []
$defs = []
$arg_config = []

include MakeMakefile
$DLDFLAGS = with_config('dldflags', ENV.fetch('DLDFLAGS', MakeMakefile::CONFIG['DLDFLAGS'])).dup
$CFLAGS += " #{with_config('cflags')}" if with_config('cflags').is_a?(String)
$CPPFLAGS += " #{with_config('cppflags')}" if with_config('cppflags').is_a?(String)
$LDFLAGS += " #{with_config('ldflags')}" if with_config('ldflags').is_a?(String)
dir_config('opt')
