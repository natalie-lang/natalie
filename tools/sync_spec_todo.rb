#!/usr/bin/env ruby

require 'open3'

abort "Usage: #{$PROGRAM_NAME} [path/to/ruby_spec]" if ARGV.length > 1

root = File.expand_path('..', __dir__)
upstream = File.expand_path(ARGV.fetch(0, '../ruby_spec'), root)
spec_dir = File.join(root, 'spec')
todo = File.join(spec_dir, 'TODO.md')
abort "Upstream spec directory not found: #{upstream}" unless File.directory?(upstream)

paths = Dir.glob('**/*_spec.rb', base: upstream).select { |path| File.file?(File.join(upstream, path)) }
abort "No upstream specs found in #{upstream}" if paths.empty?

original = File.read(todo) if File.file?(todo)
previous = {}
if original
  _, body = original.split("## Specs\n", 2)
  abort "Missing ## Specs section in #{todo}" unless body
  previous = body.scan(/^- \[([ x-])\] (.+)$/).to_h { |status, path| [path, status] }
end

source = 'ruby/spec'
if File.exist?(File.join(upstream, '.git'))
  revision, status = Open3.capture2('git', '-C', upstream, 'rev-parse', '--verify', 'HEAD')
  abort "Could not read the upstream revision in #{upstream}" unless status.success?
  source += " `#{revision.strip}`"
end

counts = Hash.new(0)
sections =
  paths
    .group_by { |path| File.dirname(path) }
    .sort_by { |directory, _| directory.split('/') }
    .map do |directory, specs|
      entries =
        specs.sort.map do |path|
          local_path = File.join(spec_dir, path)
          status =
            if !File.file?(local_path)
              ' '
            elsif previous[path] == 'x' && File.binread(local_path) == File.binread(File.join(upstream, path))
              'x'
            else
              '-'
            end
          counts[status] += 1
          "- [#{status}] #{path}"
        end
      "### #{directory}\n\n#{entries.join("\n")}"
    end

updated = <<~MARKDOWN
  # Ruby Spec Porting TODO

  Source baseline is #{source}. Paths are relative to `spec/`.

  | Marker | Status |
  | --- | --- |
  | `[ ]` | Missing locally |
  | `[-]` | Present with local changes or awaiting verification |
  | `[x]` | Matches upstream and ran examples successfully on Natalie |

  Run `ruby tools/sync_spec_todo.rb` with the sibling `../ruby_spec` checkout, or
  pass a different upstream directory. The script preserves verified entries
  while their files match upstream. After running a matching spec with at least
  one example and checking for expected failures in its dependencies, mark it
  `[x]`.

  ## Specs

  #{sections.join("\n\n")}
MARKDOWN

File.write(todo, updated) if updated != original
puts "Synced #{paths.length} specs (#{counts['x']} verified, #{counts['-']} partial or unverified, #{counts[' ']} missing)."
