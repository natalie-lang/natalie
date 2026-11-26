require_relative 'natalie'

# This is a pretty simple "C API" which basically just loads up all of the
# Natalie Parser and Compiler inside the calling process. This allows us to
# build a libnat.so shared object that can be loaded and initialized from
# another, much smaller Natalie program. For examples of this usage, see:
#
# - test/natalie/libnat_test.rb
# - lib/natalie/repl.rb
#
# The compiler exports the library's initializer as `nat_init_libnat`.
