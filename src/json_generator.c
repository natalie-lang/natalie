#include "../include/natalie/cext/ruby.h"

// The Ruby loader orders these requires around extension initialization.
#define rb_require(name) ((void)0)
#define Init_generator nat_json_init_generator
#include "../ext/json/ext/json/ext/generator/generator.c"

uint32_t nat_json_load_generator(void *env, VALUE self, const VALUE *args,
    size_t count, VALUE *payload) {
    return nat_c_extension_init(env, nat_json_init_generator, payload);
}
