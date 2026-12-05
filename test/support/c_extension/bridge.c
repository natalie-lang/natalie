#include "../../../include/natalie/cext/ruby.h"

typedef struct {
    VALUE value;
} FixtureData;

static void mark_fixture(void *pointer) {
    FixtureData *data = pointer;
    rb_gc_mark(data->value);
}

static const rb_data_type_t fixture_type = {
    .wrap_struct_name = "CExtensionFixture",
    .function = { .dmark = mark_fixture, .dfree = RUBY_DEFAULT_FREE },
};

static VALUE allocate_fixture(VALUE klass) {
    FixtureData *data;
    VALUE object = TypedData_Make_Struct(klass, FixtureData, &fixture_type, data);
    data->value = Qnil;
    return object;
}

static VALUE initialize_fixture(VALUE self, VALUE value) {
    FixtureData *data;
    TypedData_Get_Struct(self, FixtureData, &fixture_type, data);
    RB_OBJ_WRITE(self, &data->value, value);
    return self;
}

static VALUE fixture_value(VALUE self) {
    FixtureData *data;
    TypedData_Get_Struct(self, FixtureData, &fixture_type, data);
    return data->value;
}

static VALUE callback(VALUE self) {
    return rb_funcall(self, rb_intern("resume"), 0);
}

static VALUE twice(VALUE self, VALUE argument) {
    VALUE value = rb_funcall(argument, rb_intern("call"), 0);
    return rb_funcall(value, rb_intern("+"), 1, value);
}

static VALUE protect(VALUE self, VALUE argument) {
    int state = 0;
    VALUE value = rb_protect(callback, argument, &state);
    if (state) {
        value = rb_errinfo();
        rb_set_errinfo(Qnil);
    }
    return value;
}

static _Thread_local VALUE owner;

static void initialize_with_owner(void) {
    rb_define_alloc_func(owner, allocate_fixture);
    rb_define_method(owner, "initialize", (void *)initialize_fixture, 1);
    rb_define_method(owner, "value", (void *)fixture_value, 0);
    rb_define_singleton_method(owner, "twice", (void *)twice, 1);
    rb_define_singleton_method(owner, "protect", (void *)protect, 1);
}

uint32_t nat_test_c_extension_init(void *env, VALUE self, const VALUE *args,
    size_t count, VALUE *payload) {
    owner = args[0];
    uint32_t status = nat_c_extension_init(env, initialize_with_owner, payload);
    owner = Qnil;
    return status;
}
