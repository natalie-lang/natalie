#include "../../../include/natalie/cext/ruby.h"
#include "../../../include/natalie/cext/ruby/encoding.h"
#include "../../../include/natalie/cext/ruby/thread.h"

#include <poll.h>
#include <stdatomic.h>
#include <time.h>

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

static void *call_with_gvl(void *argument) {
    return (void *)(uintptr_t)rb_funcall((VALUE)(uintptr_t)argument, rb_intern("call"), 0);
}

static void *call_without_gvl(void *argument) {
    return rb_thread_call_with_gvl(call_with_gvl, argument);
}

static VALUE blocking_callback(VALUE self, VALUE argument) {
    (void)self;
    return (VALUE)(uintptr_t)rb_thread_call_without_gvl(call_without_gvl, (void *)(uintptr_t)argument, NULL, NULL);
}

static void stop_waiting(void *argument) {
    atomic_store((atomic_bool *)argument, true);
}

static void *wait_for_interrupt(void *argument) {
    const struct timespec step = { .tv_nsec = 1000000 };
    for (int attempt = 0; attempt < 2000 && !atomic_load((atomic_bool *)argument); ++attempt)
        nanosleep(&step, NULL);
    return NULL;
}

static VALUE intern_utf8(VALUE self, VALUE string) {
    (void)self;
    return rb_enc_interned_str(RSTRING_PTR(string), RSTRING_LEN(string), rb_utf8_encoding());
}

static void *wait_for_io(void *argument) {
    struct pollfd fd = { .fd = *(int *)argument, .events = POLLIN };
    return (void *)(uintptr_t)(poll(&fd, 1, 2000) == -1 && errno == EINTR);
}

static VALUE blocking_io(VALUE self, VALUE descriptor) {
    (void)self;
    int fd = NUM2INT(descriptor);
    return rb_thread_call_without_gvl(wait_for_io, &fd, RUBY_UBF_IO, NULL) ? Qtrue : Qfalse;
}

static VALUE blocking_wait(VALUE self) {
    (void)self;
    atomic_bool interrupted = false;
    rb_thread_call_without_gvl(wait_for_interrupt, &interrupted, stop_waiting, &interrupted);
    return interrupted ? Qtrue : Qfalse;
}

static VALUE convert_chunks(VALUE self, VALUE first, VALUE second) {
    (void)self;
    rb_econv_t *converter = rb_econv_open("UTF-8", "UTF-16LE", 0);
    if (!converter)
        rb_raise(rb_eRuntimeError, "could not open converter");

    VALUE chunks[] = { first, second };
    unsigned char output[16];
    unsigned char *destination = output;

    for (size_t index = 0; index < 2; ++index) {
        const unsigned char *source = (const unsigned char *)RSTRING_PTR(chunks[index]);
        const unsigned char *source_end = source + RSTRING_LEN(chunks[index]);
        int flags = index == 0 ? ECONV_PARTIAL_INPUT : 0;
        rb_econv_result_t result = rb_econv_convert(converter, &source, source_end, &destination, output + sizeof(output), flags);
        if (source != source_end || result != (index == 0 ? econv_source_buffer_empty : econv_finished)) {
            rb_econv_close(converter);
            rb_raise(rb_eRuntimeError, "unexpected conversion result");
        }
    }

    rb_econv_close(converter);
    return rb_enc_str_new((const char *)output, destination - output, rb_find_encoding(rb_str_new_cstr("UTF-16LE")));
}

static VALUE unsigned_integer(VALUE self, VALUE value) {
    (void)self;
    return ULL2NUM(NUM2ULL(value));
}

static VALUE checked_ushort(VALUE self, VALUE value) {
    (void)self;
    return UINT2NUM(NUM2USHORT(value));
}

static VALUE coerce_add(VALUE self, VALUE left, VALUE right) {
    (void)self;
    return rb_num_coerce_bin(left, right, '+');
}

static VALUE scan_args_with_rest(int argc, const VALUE *argv, VALUE self) {
    (void)self;
    VALUE required, optional, rest, trailing, keywords, block;
    rb_scan_args(argc, argv, "11*1:&", &required, &optional, &rest, &trailing, &keywords, &block);
    return rb_ary_new3(6, required, optional, rest, trailing, keywords, block);
}

static VALUE native_string_buffer(VALUE self) {
    (void)self;
    VALUE buffer = rb_str_buf_new(64);
    if (RSTRING_LEN(buffer) != 0 || rb_str_capacity(buffer) < 64)
        rb_raise(rb_eRuntimeError, "unexpected string buffer");
    char *bytes = RSTRING_PTR(buffer);
    bytes[0] = 'a';
    bytes[1] = 'b';
    rb_str_set_len(buffer, 2);
    return buffer;
}

static VALUE append_encoded(VALUE self, VALUE string, VALUE source) {
    (void)self;
    long offset = RSTRING_LEN(source) ? 1 : 0;
    return rb_enc_str_buf_cat(string, RSTRING_PTR(source) + offset, RSTRING_LEN(source) - offset, rb_enc_get(source));
}

static VALUE unlock_string(VALUE string) {
    return rb_str_unlocktmp(string);
}

static VALUE locked_string(VALUE self, VALUE string) {
    (void)self;
    rb_str_locktmp(string);
    return rb_ensure(rb_yield, string, unlock_string, string);
}

static VALUE collect_yield(RB_BLOCK_CALL_FUNC_ARGLIST(yielded, data)) {
    (void)yielded;
    (void)blockarg;
    return rb_ary_push(data, rb_ary_new_from_values(argc, argv));
}

static VALUE collect_yields(VALUE self, VALUE object) {
    (void)self;
    VALUE result = rb_ary_new();
    rb_block_call(object, rb_intern("each"), 0, NULL, collect_yield, result);
    return result;
}

static VALUE stop_after_first(RB_BLOCK_CALL_FUNC_ARGLIST(yielded, data)) {
    (void)data;
    (void)argc;
    (void)argv;
    (void)blockarg;
    rb_iter_break_value(yielded);
}

static VALUE first_yield(VALUE self, VALUE object) {
    (void)self;
    return rb_block_call(object, rb_intern("each"), 0, NULL, stop_after_first, Qnil);
}

static VALUE catch_callback(RB_BLOCK_CALL_FUNC_ARGLIST(yielded, callback)) {
    (void)argc;
    (void)argv;
    (void)blockarg;
    return rb_funcall(callback, rb_intern("call"), 1, yielded);
}

static VALUE catch_from_callback(VALUE self, VALUE callback) {
    (void)self;
    return rb_catch("native_tag", catch_callback, callback);
}

static VALUE array_stack(VALUE self, VALUE array, VALUE start, VALUE length) {
    (void)self;
    VALUE slice = rb_ary_subseq(array, NUM2LONG(start), NUM2LONG(length));
    VALUE value = rb_ary_pop(array);
    return rb_assoc_new(slice, value);
}

static VALUE pack_integer(VALUE self, VALUE value, VALUE flags) {
    (void)self;
    unsigned char bytes[2];
    int sign = rb_integer_pack(value, bytes, sizeof(bytes), 1, 0, NUM2INT(flags));
    return rb_assoc_new(INT2NUM(sign), rb_str_new((const char *)bytes, sizeof(bytes)));
}

static VALUE seven_args(VALUE self, VALUE one, VALUE two, VALUE three, VALUE four, VALUE five, VALUE six, VALUE seven) {
    (void)self;
    VALUE values[] = { one, two, three, four, five, six, seven };
    return rb_ary_new_from_values(7, values);
}

static VALUE native_property_defined(VALUE self, VALUE object) {
    (void)self;
    return rb_ivar_defined(object, rb_intern("native_property"));
}

static VALUE apply_arguments(VALUE self, VALUE callable, VALUE args) {
    (void)self;
    rb_ary_delete(args, Qnil);
    return rb_str_plus(rb_str_new_cstr("result: "), rb_apply(callable, rb_intern("call"), args));
}

static VALUE native_property(VALUE self, VALUE object) {
    (void)self;
    return rb_ivar_get(object, rb_intern("native_property"));
}

static VALUE set_native_property(VALUE self, VALUE object, VALUE value) {
    (void)self;
    return rb_ivar_set(object, rb_intern("native_property"), value);
}

void Init_bridge(void) {
    rb_require("./bridge_setup");
    VALUE owner = rb_const_get(rb_cObject, rb_intern("CExtensionFixture"));
    rb_define_alloc_func(owner, allocate_fixture);
    rb_define_method(owner, "initialize", (void *)initialize_fixture, 1);
    rb_define_method(owner, "value", (void *)fixture_value, 0);
    rb_define_singleton_method(owner, "twice", (void *)twice, 1);
    rb_define_singleton_method(owner, "protect", (void *)protect, 1);
    rb_define_singleton_method(owner, "blocking_callback", (void *)blocking_callback, 1);
    rb_define_singleton_method(owner, "intern_utf8", (void *)intern_utf8, 1);
    rb_define_singleton_method(owner, "blocking_io", (void *)blocking_io, 1);
    rb_define_singleton_method(owner, "blocking_wait", (void *)blocking_wait, 0);
    rb_define_singleton_method(owner, "convert_chunks", (void *)convert_chunks, 2);
    rb_define_singleton_method(owner, "unsigned_integer", (void *)unsigned_integer, 1);
    rb_define_singleton_method(owner, "checked_ushort", (void *)checked_ushort, 1);
    rb_define_singleton_method(owner, "coerce_add", (void *)coerce_add, 2);
    rb_define_singleton_method(owner, "scan_args_with_rest", (void *)scan_args_with_rest, -1);
    rb_define_singleton_method(owner, "native_string_buffer", (void *)native_string_buffer, 0);
    rb_define_singleton_method(owner, "append_encoded", (void *)append_encoded, 2);
    rb_define_singleton_method(owner, "locked_string", (void *)locked_string, 1);
    rb_define_singleton_method(owner, "collect_yields", (void *)collect_yields, 1);
    rb_define_singleton_method(owner, "first_yield", (void *)first_yield, 1);
    rb_define_singleton_method(owner, "catch_from_callback", (void *)catch_from_callback, 1);
    rb_define_singleton_method(owner, "array_stack", (void *)array_stack, 3);
    rb_define_singleton_method(owner, "pack_integer", (void *)pack_integer, 2);
    rb_define_singleton_method(owner, "seven_args", (void *)seven_args, 7);
    rb_define_singleton_method(owner, "native_property_defined", (void *)native_property_defined, 1);
    rb_define_singleton_method(owner, "apply_arguments", (void *)apply_arguments, 2);
    rb_define_singleton_method(owner, "native_property", (void *)native_property, 1);
    rb_define_singleton_method(owner, "set_native_property", (void *)set_native_property, 2);
    rb_require("./bridge_state");
}
