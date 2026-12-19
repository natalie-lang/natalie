module Natalie
  class Compiler
    # Compile a REPL-style unit against the captured slot layout. Only names
    # and addresses cross the process boundary. The values stay in the caller.
    def self.compile_eval(dir, line, encoding, build)
      source = File.binread(File.join(dir, 'source')).force_encoding(encoding)
      file = File.read(File.join(dir, 'file'))
      layout = File.binread(File.join(dir, 'layout')).force_encoding(Encoding::UTF_8)
      vars = {}
      layout
        .split("\0", -1)
        .each_with_index do |scope, depth|
          scope
            .split("\n", -1)
            .each_with_index do |name, index|
              next if name.empty? || name.start_with?(':')
              vars[name.to_sym] ||= {
                name: "#{name}_var",
                captured: true,
                declared: true,
                index: index,
                eval_depth: depth + 1,
              }
            end
        end
      parser = Parser.new(source, file, locals: vars.keys, line: line)
      compiler =
        new(ast: parser.ast, path: file, encoding: parser.encoding(default: source.encoding), options: { build: build })
      compiler.repl = true
      compiler.vars = vars
      load_path_file = File.join(dir, 'load-path')
      compiler.load_path = Marshal.load(File.binread(load_path_file)) if File.file?(load_path_file)
      compiler.out_path = File.join(dir, 'eval.so')
      compiler.compile
      File.write(File.join(dir, 'new-locals'), '') if vars.any? { |_, var| !var[:eval_depth] }
    rescue Parser::ParseError => e
      File.write(File.join(dir, 'syntax-error'), e.message)
      exit 1
    end
  end
end
