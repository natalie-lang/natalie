#include "../include/natalie/cext/ruby.h"

// The Ruby loader orders these requires around extension initialization.
#define rb_require(name) ((void)0)
#define Init_parser nat_json_init_parser
#include "../build/json/parser.c"

uint32_t nat_json_load_parser(void *env, VALUE self, const VALUE *args,
    size_t count, VALUE *payload) {
    return nat_c_extension_init(env, nat_json_init_parser, payload);
}
