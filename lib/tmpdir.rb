# frozen_string_literal: true

require 'etc' # For Dir.tmp fallback to Etc.systmpdir
require 'fileutils'

class Dir
  def self.tmpdir
    directory = ENV['TMPDIR']&.b
    directory = Etc.systmpdir if directory.nil? || directory.empty?
    File.expand_path(directory)
  end

  def self.mktmpdir(*args)
    raise ArgumentError, 'TODO: Support arguments' unless args.empty?

    base = tmpdir
    path = nil
    loop do
      path = File.join(base, Random.urandom(6).unpack1('H*'))
      Dir.mkdir(path, 0o700)
      break
    rescue Errno::EEXIST
      next
    end
    return path unless block_given?

    begin
      yield path
    ensure
      FileUtils.rm_rf(path)
    end
  end
end
