# frozen_string_literal: true

Gem::Specification.new do |spec|
  spec.name = 'stringio'
  spec.version = File.read(File.join(__dir__, 'lib/stringio.rb'))[/^\s*VERSION\s*=\s*['"]([^'"]+)['"]/, 1]
  spec.authors = ['Tim Morgan and contributors']
  spec.summary = 'In-memory IO backed by a String for Natalie'
  spec.homepage = 'https://github.com/natalie-lang/natalie'
  spec.license = 'MIT'
  spec.files = ['lib/stringio.rb']
end
