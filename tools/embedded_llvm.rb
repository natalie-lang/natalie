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
    flags = symbols.flat_map { |name| ["-Wl,-u,#{name}", "-Wl,--export-dynamic-symbol=#{name}"] }
    # REPL objects resolve their runtime calls in the compiler executable.
    flags << '-Wl,--export-dynamic-symbol=nat_*'
    components = %w[native passes irreader]
    archives = config('--link-static', '--libfiles', *components).split
    dependencies = config('--link-static', '--system-libs', *components).shellsplit
    [*flags, '-Wl,--start-group', *archives, '-Wl,--end-group', '-lstdc++', *dependencies]
  end
end
