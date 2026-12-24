require 'open3'
require 'shellwords'
require_relative '../lib/natalie/compiler/backends/llvm_backend/native'

# Only the installed compiler needs LLVM. Pull in the C API used by Native
# and export those symbols for libffi's lookups in the current process.
module EmbeddedLLVM
  extend self

  def config(*options)
    tool = ENV.fetch('LLVM_CONFIG', 'llvm-config')
    output, status = Open3.capture2(tool, *options)
    raise "#{tool} #{options.join(' ')} failed" unless status.success?
    output.strip
  end

  def flags
    native = Natalie::Compiler::LlvmBackend::Native
    symbols = native::SIGNATURES.map { |signature| signature[/LLVM\w+/] }
    symbols.concat(native.target_initializers(config('--host-target')))
    components = %w[native passes irreader]
    archives = config('--link-static', '--libfiles', *components).split
    dependencies = config('--link-static', '--system-libs', *components).shellsplit
    if RUBY_PLATFORM.include?('darwin')
      # The build directory shadows system -lz with a non-relocatable dylib.
      dependencies.map! { |flag| flag == '-lz' ? 'build/zlib/libz.a' : flag }
      # Homebrew LLVM reports -lzstd without its library search path.
      if dependencies.include?('-lzstd')
        paths, status = Open3.capture2(ENV.fetch('PKG_CONFIG', 'pkg-config'), '--libs-only-L', 'libzstd')
        dependencies.unshift(*paths.shellsplit) if status.success?
      end
      # ld64 rescans archives and prefixes C symbols with an underscore.
      flags = symbols.map { |name| "-Wl,-u,_#{name}" }
      return *flags, '-Wl,-export_dynamic', *archives, '-lc++', *dependencies
    end

    flags = symbols.flat_map { |name| ["-Wl,-u,#{name}", "-Wl,--export-dynamic-symbol=#{name}"] }
    # REPL objects resolve their runtime calls in the compiler executable.
    flags << '-Wl,--export-dynamic-symbol=nat_*'
    [*flags, '-Wl,--start-group', *archives, '-Wl,--end-group', '-lstdc++', *dependencies]
  end
end
