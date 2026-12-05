#include "../include/natalie/cext/ruby.h"

// The Ruby loader orders these requires around extension initialization.
#define rb_require(name) ((void)0)
#define Init_parser nat_json_init_parser
#include "../build/json/parser.c"
