require 'open3'
require 'shellwords'
require_relative '../../../lib/natalie'

module LlvmObjectLinker
  NIL_VALUE = 4

  # Links relocatable objects into an executable whose program runs each
  # object's initializer in order, printing each result with `p` when asked.
  def link_initializer_objects(objects, executable, print_results: false)
    compiler = Natalie::Compiler.new(ast: nil, path: '(object host)')
    compiler.out_path = executable
    context = { required_cpp_files: {}, source_path: '(object host)', compile_c_flags: [], compile_ld_flags: [] }
    names = objects.map { |path| "nat_init_#{Natalie::Compiler::NativeBuild.object_name(path)}" }
    calls =
      names.map do |name|
        call = "status = #{name}(env, self, &value); if (status) { *outcome = value; return status; }"
        next call unless print_results

        "#{call}\n    status = nat_llvm_send_checked(env, self, self, \"p\", 1, &value, 0, 0, \"(object host)\", 0, #{NIL_VALUE}, 0, 0, outcome);\n    if (status) return status;"
      end
    source = <<~C
      #include <stdint.h>

      extern uint32_t nat_llvm_send_checked(void *, uint64_t, uint64_t, const char *, uint64_t, const uint64_t *, int, int, const char *, uint64_t, uint64_t, int, int, uint64_t *);
      extern int nat_rust_main(int, char **, uint32_t (*)(void *, uint64_t, uint64_t *), uint32_t);
      #{names.map { |name| "extern uint32_t #{name}(void *, uint64_t, uint64_t *);" }.join("\n")}

      static uint32_t run(void *env, uint64_t self, uint64_t *outcome) {
          uint64_t value = 0;
          uint32_t status;
          #{calls.join("\n    ")}
          *outcome = #{NIL_VALUE};
          return 0;
      }

      int main(int argc, char **argv) {
          return nat_rust_main(argc, argv, run, 0);
      }
    C
    c_path = File.join(File.dirname(executable), 'object-host.c')
    host = File.join(File.dirname(executable), 'object-host.o')
    File.write(c_path, source)
    output, status = Open3.capture2e(ENV.fetch('CC', 'cc'), '-c', '-o', host, c_path)
    raise "could not compile the object host:\n#{output}" unless status.success?

    Natalie::Compiler::NativeBuild::Linker.new(
      in_paths: [host, *objects],
      out_path: executable,
      compiler: compiler,
      compiler_context: context,
      keep_inputs: true,
    ).link
  end
end
