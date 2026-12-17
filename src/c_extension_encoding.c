#include "../include/natalie/cext/ruby/encoding.h"

struct rb_econv_t {
    VALUE object;
};

extern uint32_t nat_cext_econv_prepare_options(void *, VALUE, int *, VALUE *);
extern void nat_rust_gc_lock(void);
extern void nat_rust_gc_unlock(void);

int rb_econv_prepare_opts(VALUE options, VALUE *converter_options) {
    *converter_options = Qnil;
    if (NIL_P(options))
        return 0;

    VALUE copy = rb_funcallv(options, rb_intern("dup"), 0, NULL);
    VALUE payload;
    int flags = 0;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_econv_prepare_options(nat_c_extension_env(), copy, &flags, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
    *converter_options = rb_obj_freeze(copy);
    return flags;
}

static VALUE open_converter(VALUE raw) {
    const VALUE *args = (const VALUE *)(uintptr_t)raw;
    VALUE encoding = nat_c_core_class("Encoding");
    VALUE klass = rb_const_get_at(encoding, rb_intern("Converter"));
    if (NIL_P(args[3]))
        return rb_class_new_instance(3, args, klass);
    return rb_class_new_instance_kw(4, args, klass, RB_PASS_KEYWORDS);
}

rb_econv_t *rb_econv_open_opts(const char *source, const char *destination, int flags, VALUE options) {
    if (!*source && !*destination) {
        source = "ASCII-8BIT";
        destination = source;
    }

    VALUE args[] = { rb_str_new_cstr(source), rb_str_new_cstr(destination), INT2NUM(flags), options };
    VALUE previous_error = rb_errinfo();
    int state;
    VALUE object = rb_protect(open_converter, (VALUE)(uintptr_t)args, &state);
    if (state) {
        if (!rb_obj_is_kind_of(rb_errinfo(), nat_c_core_class("Encoding::ConverterNotFoundError")))
            rb_jump_tag(state);
        rb_set_errinfo(previous_error);
        return NULL;
    }

    rb_econv_t *converter = ALLOC(rb_econv_t);
    converter->object = object;
    rb_gc_register_address(&converter->object);
    return converter;
}

rb_econv_t *rb_econv_open(const char *source, const char *destination, int flags) {
    return rb_econv_open_opts(source, destination, flags, Qnil);
}

void rb_econv_close(rb_econv_t *converter) {
    if (!converter)
        return;
    rb_gc_unregister_address(&converter->object);
    xfree(converter);
}

static VALUE primitive_convert(rb_econv_t *converter, VALUE input, VALUE output, VALUE capacity, int flags) {
    VALUE args[] = { input, output, Qnil, capacity, Qnil };
    if (!(flags & (ECONV_PARTIAL_INPUT | ECONV_AFTER_OUTPUT)))
        return rb_funcallv(converter->object, rb_intern("primitive_convert"), 4, args);

    VALUE options = rb_hash_new();
    if (flags & ECONV_PARTIAL_INPUT)
        rb_hash_aset(options, ID2SYM(rb_intern("partial_input")), Qtrue);
    if (flags & ECONV_AFTER_OUTPUT)
        rb_hash_aset(options, ID2SYM(rb_intern("after_output")), Qtrue);
    args[4] = options;
    return rb_funcallv_kw(converter->object, rb_intern("primitive_convert"), 5, args, RB_PASS_KEYWORDS);
}

static rb_econv_result_t conversion_result(VALUE result) {
    static const char *const names[] = {
        "invalid_byte_sequence",
        "undefined_conversion",
        "destination_buffer_full",
        "source_buffer_empty",
        "finished",
        "after_output",
        "incomplete_input",
    };
    for (size_t index = 0; index < sizeof(names) / sizeof(names[0]); ++index) {
        if (result == ID2SYM(rb_intern(names[index])))
            return (rb_econv_result_t)index;
    }
    rb_raise(rb_eRuntimeError, "unknown encoding conversion result");
}

rb_econv_result_t rb_econv_convert(rb_econv_t *converter, const unsigned char **source,
    const unsigned char *source_end, unsigned char **destination, unsigned char *destination_end, int flags) {
    long input_length = source && *source ? source_end - *source : 0;
    VALUE input = source && *source ? rb_str_new((const char *)*source, input_length) : Qnil;
    VALUE output = rb_str_new_cstr("");
    VALUE result = primitive_convert(converter, input, output, LONG2NUM(destination_end - *destination), flags);
    if (!NIL_P(input))
        *source += input_length - RSTRING_LEN(input);
    long output_length = RSTRING_LEN(output);
    const unsigned char *bytes = (const unsigned char *)RSTRING_PTR(output);
    for (long index = 0; index < output_length; ++index)
        (*destination)[index] = bytes[index];
    *destination += output_length;
    return conversion_result(result);
}

void rb_econv_check_error(rb_econv_t *converter) {
    VALUE error = rb_funcallv(converter->object, rb_intern("last_error"), 0, NULL);
    if (!NIL_P(error))
        rb_exc_raise(error);
}

VALUE rb_econv_str_convert(rb_econv_t *converter, VALUE string, int flags) {
    VALUE input = rb_str_dup(StringValue(string));
    VALUE output = rb_str_new_cstr("");
    primitive_convert(converter, input, output, Qnil, flags);
    rb_econv_check_error(converter);
    return output;
}

typedef struct {
    rb_econv_t *converter;
    VALUE string;
} Conversion;

static VALUE convert_string(VALUE raw) {
    const Conversion *conversion = (const Conversion *)(uintptr_t)raw;
    return rb_econv_str_convert(conversion->converter, conversion->string, 0);
}

VALUE rb_str_conv_enc_opts(VALUE string, rb_encoding *source, rb_encoding *destination, int flags, VALUE options) {
    if (!flags && NIL_P(options))
        return rb_str_conv_enc(string, source, destination);
    if (!source)
        source = rb_enc_get(string);
    if (!destination)
        return string;

    rb_econv_t *converter = rb_econv_open_opts(rb_enc_name(source), rb_enc_name(destination), flags, options);
    if (!converter)
        return string;
    Conversion conversion = { converter, string };
    VALUE previous_error = rb_errinfo();
    int state;
    VALUE result = rb_protect(convert_string, (VALUE)(uintptr_t)&conversion, &state);
    rb_econv_close(converter);
    if (!state)
        return result;
    if (!rb_obj_is_kind_of(rb_errinfo(), nat_c_core_class("EncodingError")))
        rb_jump_tag(state);
    rb_set_errinfo(previous_error);
    return string;
}
