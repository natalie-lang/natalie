#include "../include/natalie/cext/ruby.h"

#include <setjmp.h>
#include <stdlib.h>

typedef struct {
    void *env;
    jmp_buf *target;
    const NatCRequire *requires;
    size_t require_count;
    NatCValue error;
    uint32_t status;
} ExtensionFrame;

extern void **nat_c_extension_frame_slot(void);
extern void nat_rust_gc_lock(void);
extern void nat_rust_gc_unlock(void);

static ExtensionFrame *current_frame(void) {
    ExtensionFrame *frame = *nat_c_extension_frame_slot();
    if (!frame)
        abort();
    return frame;
}

void *nat_c_extension_env(void) {
    return current_frame()->env;
}

NatCValue nat_c_extension_error(void) {
    return current_frame()->error;
}

void nat_c_extension_set_error(NatCValue payload) {
    current_frame()->error = payload;
}

_Noreturn void nat_c_extension_jump(int status, NatCValue payload) {
    ExtensionFrame *frame = current_frame();
    frame->error = payload;
    frame->status = status;
    longjmp(*frame->target, 1);
}

NatCValue nat_c_extension_outcome(uint32_t status, NatCValue payload) {
    if (status)
        nat_c_extension_jump(status, payload);
    return payload;
}

NatCValue nat_c_extension_protect(NatCProtected callback, NatCValue argument, int *state) {
    ExtensionFrame *frame = current_frame();
    jmp_buf target;
    jmp_buf *previous = frame->target;
    frame->target = &target;
    if (setjmp(target) != 0) {
        frame->target = previous;
        if (state)
            *state = frame->status;
        return Qnil;
    }
    NatCValue value = callback(argument);
    frame->target = previous;
    if (state)
        *state = 0;
    return value;
}

typedef struct {
    void *function;
    size_t argc;
    const NatCValue *argv;
    int arity;
    NatCValue self;
} ExtensionCall;

static NatCValue dispatch(NatCValue raw) {
    const ExtensionCall *call = (const ExtensionCall *)(uintptr_t)raw;
    switch (call->arity) {
    case -3:
        ((NatCInitializer)call->function)();
        return Qnil;
    case -1:
        return ((NatCValue (*)(int, const NatCValue *, NatCValue))call->function)(
            (int)call->argc, call->argv, call->self);
    case 0:
        return ((NatCValue (*)(NatCValue))call->function)(call->self);
    case 1:
        return ((NatCValue (*)(NatCValue, NatCValue))call->function)(call->self, call->argv[0]);
    case 2:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1]);
    case 3:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2]);
    default:
        abort();
    }
}

static uint32_t invoke(void *env, const ExtensionCall *call, const NatCRequire *requires,
    size_t require_count, NatCValue *payload) {
    ExtensionFrame frame = { .env = env, .requires = requires, .require_count = require_count, .error = Qnil };
    void **slot = nat_c_extension_frame_slot();
    void *previous = *slot;
    *slot = &frame;
    int state;
    // MRI extensions can rely on exclusive access to native data and String
    // buffers between Ruby calls. Release the heap lock before calling back
    // into Ruby, where a callback can block, yield, or enter another extension.
    nat_rust_gc_lock();
    NatCValue value = nat_c_extension_protect(dispatch, (NatCValue)(uintptr_t)call, &state);
    nat_rust_gc_unlock();
    *slot = previous;
    *payload = state ? frame.error : value;
    return state;
}

uint32_t nat_c_extension_invoke(void *env, void *function, int arity, NatCValue self,
    size_t argc, const NatCValue *argv, NatCValue *payload) {
    ExtensionCall call = { function, argc, argv, arity, self };
    return invoke(env, &call, NULL, 0, payload);
}

uint32_t nat_c_extension_load(void *env, NatCInitializer init, const NatCRequire *requires,
    size_t require_count, NatCValue *payload) {
    ExtensionCall call = { .function = (void *)init, .arity = -3, .self = Qnil };
    return invoke(env, &call, requires, require_count, payload);
}

extern uint32_t nat_llvm_load_checked(void *, const char *, NatCFileBody, int, int64_t, VALUE *);

VALUE rb_require(const char *feature) {
    ExtensionFrame *frame = current_frame();
    for (size_t i = 0; i < frame->require_count; i++) {
        const NatCRequire *dependency = &frame->requires[i];
        if (strcmp(feature, dependency->feature) != 0)
            continue;
        VALUE payload;
        nat_rust_gc_unlock();
        uint32_t status = nat_llvm_load_checked(frame->env, dependency->path, dependency->body, 1, dependency->return_point, &payload);
        nat_rust_gc_lock();
        return nat_c_extension_outcome(status, payload);
    }
    rb_raise(nat_c_core_class("LoadError"), "C extension dependency was not declared: %s", feature);
}

extern uint32_t nat_c_extension_define_method(void *, NatCValue, const char *, void *, int,
    uint32_t, _Bool, NatCValue *);
extern uint32_t nat_c_extension_intern(const char *, NatCValue *);
extern uint32_t nat_c_extension_send(void *, NatCValue, NatCValue, size_t, const NatCValue *, NatCValue *);

static void nat_c_define_method(NatCValue owner, const char *name, void *function, int arity,
    uint32_t visibility, _Bool singleton) {
    NatCValue payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_c_extension_define_method(nat_c_extension_env(), owner, name,
        function, arity, visibility, singleton, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
}

static NatCValue nat_c_intern(const char *name) {
    NatCValue payload;
    uint32_t status = nat_c_extension_intern(name, &payload);
    return nat_c_extension_outcome(status, payload);
}

static NatCValue nat_c_send(NatCValue receiver, NatCValue name, size_t argc, const NatCValue *argv) {
    NatCValue payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_c_extension_send(nat_c_extension_env(), receiver, name, argc, argv, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

ID rb_intern(const char *name) {
    return nat_c_intern(name);
}

void rb_define_method(VALUE owner, const char *name, void *function, int arity) {
    nat_c_define_method(owner, name, function, arity, 2, 0);
}

void rb_define_private_method(VALUE owner, const char *name, void *function, int arity) {
    nat_c_define_method(owner, name, function, arity, 0, 0);
}

void rb_define_singleton_method(VALUE owner, const char *name, void *function, int arity) {
    nat_c_define_method(owner, name, function, arity, 2, 1);
}

VALUE rb_funcallv(VALUE receiver, ID name, int argc, const VALUE *argv) {
    return nat_c_send(receiver, name, (size_t)argc, argv);
}

VALUE rb_funcall(VALUE receiver, ID name, int argc, ...) {
    if (argc < 0 || argc > 64)
        abort();
    VALUE argv[64];
    va_list args;
    va_start(args, argc);
    for (int i = 0; i < argc; i++)
        argv[i] = va_arg(args, VALUE);
    va_end(args);
    return rb_funcallv(receiver, name, argc, argv);
}

VALUE rb_protect(NatCProtected callback, VALUE argument, int *state) {
    return nat_c_extension_protect(callback, argument, state);
}

VALUE rb_errinfo(void) {
    return nat_c_extension_error();
}

void rb_set_errinfo(VALUE value) {
    nat_c_extension_set_error(value);
}

void rb_jump_tag(int status) {
    if (status)
        nat_c_extension_jump(status, nat_c_extension_error());
}

extern uint32_t nat_c_extension_prepare_raise(void *, VALUE, VALUE *);

_Noreturn void rb_exc_raise(VALUE value) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_c_extension_prepare_raise(nat_c_extension_env(), value, &payload);
    nat_rust_gc_lock();
    nat_c_extension_jump(status, payload);
}

extern uint32_t nat_c_extension_set_allocator(void *, VALUE, void *, VALUE *);
extern uint32_t nat_c_extension_wrap_data(void *, VALUE, void *, VALUE *);
extern void *nat_c_extension_data(VALUE);
extern void nat_c_extension_register_static_root(const VALUE *);
extern void nat_rust_visit_value(void *, VALUE);
extern uint32_t nat_c_extension_wrong_data_type(void *, VALUE *);

void rb_define_alloc_func(VALUE owner, rb_alloc_func_t allocate) {
    VALUE payload;
    uint32_t status = nat_c_extension_set_allocator(nat_c_extension_env(), owner, (void *)allocate, &payload);
    nat_c_extension_outcome(status, payload);
}

typedef struct {
    const rb_data_type_t *type;
    void *data;
} WrappedData;

void nat_c_extension_drop_data(void *ptr) {
    WrappedData *wrapped = ptr;
    if (wrapped->data) {
        void (*cleanup)(void *) = wrapped->type->function.dfree;
        if (cleanup && cleanup != RUBY_DEFAULT_FREE)
            cleanup(wrapped->data);
        if (cleanup == RUBY_DEFAULT_FREE || (wrapped->type->flags & RUBY_TYPED_EMBEDDABLE))
            free(wrapped->data);
    }
    free(wrapped);
}

static _Thread_local void *mark_visitor;

void nat_c_extension_trace_data(void *ptr, void *visitor) {
    WrappedData *wrapped = ptr;
    if (wrapped->data && wrapped->type->function.dmark) {
        void *previous = mark_visitor;
        mark_visitor = visitor;
        wrapped->type->function.dmark(wrapped->data);
        mark_visitor = previous;
    }
}

VALUE nat_c_data_make(VALUE klass, const rb_data_type_t *type, size_t size, void **data) {
    WrappedData *wrapped = malloc(sizeof(*wrapped));
    if (!wrapped)
        rb_raise(nat_c_core_class("NoMemoryError"), "failed to allocate C extension data");
    *wrapped = (WrappedData) { .type = type, .data = calloc(1, size ? size : 1) };
    if (!wrapped->data) {
        free(wrapped);
        rb_raise(nat_c_core_class("NoMemoryError"), "failed to allocate C extension data");
    }
    VALUE payload;
    uint32_t status = nat_c_extension_wrap_data(nat_c_extension_env(), klass, wrapped, &payload);
    if (status) {
        free(wrapped->data);
        free(wrapped);
    } else {
        *data = wrapped->data;
    }
    return nat_c_extension_outcome(status, payload);
}

void *rb_check_typeddata(VALUE value, const rb_data_type_t *type) {
    WrappedData *wrapped = nat_c_extension_data(value);
    if (wrapped) {
        for (const rb_data_type_t *descriptor = wrapped->type; descriptor; descriptor = descriptor->parent) {
            if (descriptor == type)
                return wrapped->data;
        }
    }

    VALUE payload;
    uint32_t status = nat_c_extension_wrong_data_type(nat_c_extension_env(), &payload);
    nat_c_extension_jump(status, payload);
}

void rb_gc_mark(VALUE value) {
    if (mark_visitor)
        nat_rust_visit_value(mark_visitor, value);
}

void rb_gc_mark_movable(VALUE value) {
    rb_gc_mark(value);
}

VALUE rb_gc_location(VALUE value) {
    return value;
}

void rb_global_variable(VALUE *value) {
    nat_c_extension_register_static_root(value);
}

extern uint32_t nat_cext_core_class(void *, const char *, VALUE *);
extern uint32_t nat_cext_define_type(void *, VALUE, VALUE, VALUE, bool, VALUE *);
extern uint32_t nat_cext_alias(void *, VALUE, VALUE, VALUE, VALUE *);
extern uint32_t nat_cext_integer(uint64_t, bool, VALUE *);
extern uint32_t nat_cext_long(void *, VALUE, int64_t *, VALUE *);
extern uint32_t nat_cext_float(double, VALUE *);
extern uint32_t nat_cext_array(size_t, const VALUE *, VALUE *);
extern uint32_t nat_cext_hash(VALUE *);
extern uint32_t nat_cext_string(const char *, size_t, int, VALUE *);

#include "../include/natalie/cext/ruby/encoding.h"

VALUE nat_c_core_class(const char *name) {
    VALUE result;
    uint32_t status = nat_cext_core_class(nat_c_extension_env(), name, &result);
    return nat_c_extension_outcome(status, result);
}

static VALUE define_type(VALUE parent, const char *name, VALUE superclass, bool module) {
    VALUE result;
    ID symbol = rb_intern(name);
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_define_type(nat_c_extension_env(), parent, symbol, superclass, module, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_define_module(const char *name) { return rb_define_module_under(rb_cObject, name); }
VALUE rb_define_module_under(VALUE parent, const char *name) { return define_type(parent, name, Qnil, true); }
VALUE rb_define_class_under(VALUE parent, const char *name, VALUE superclass) {
    return define_type(parent, name, superclass, false);
}

void rb_define_alias(VALUE owner, const char *alias, const char *name) {
    if (!strcmp(alias, name))
        return;
    VALUE result;
    ID from = rb_intern(name);
    ID to = rb_intern(alias);
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_alias(nat_c_extension_env(), owner, to, from, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

VALUE rb_const_get(VALUE parent, ID name) { return rb_funcall(parent, rb_intern("const_get"), 1, name); }
VALUE rb_path_to_class(VALUE path) { return rb_funcall(rb_cObject, rb_intern("const_get"), 1, path); }
VALUE rb_class_name(VALUE klass) { return rb_funcall(klass, rb_intern("name"), 0); }

extern uint32_t nat_cext_class_new_instance(void *, VALUE, size_t, const VALUE *, VALUE *);

VALUE rb_class_new_instance(int argc, const VALUE *argv, VALUE klass) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_class_new_instance(nat_c_extension_env(), klass, argc, argv, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}
int rb_respond_to(VALUE value, ID method) { return RTEST(rb_funcall(value, rb_intern("respond_to?"), 1, method)); }

extern uint32_t nat_cext_ivar(void *, VALUE, ID, bool, VALUE, VALUE *);

static VALUE access_ivar(VALUE value, ID name, bool write, VALUE contents) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_ivar(nat_c_extension_env(), value, name, write, contents, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_ivar_get(VALUE value, ID name) { return access_ivar(value, name, false, Qnil); }
VALUE rb_ivar_set(VALUE value, ID name, VALUE contents) {
    return access_ivar(value, name, true, contents);
}
VALUE rb_obj_hide(VALUE value) { return value; }

void rb_check_frozen(VALUE value) {
    if (rb_obj_frozen_p(value))
        rb_raise(nat_c_core_class("FrozenError"), "can't modify frozen %V", rb_obj_class(value));
}

void Check_Type(VALUE value, int type) {
    if (!RB_TYPE_P(value, type))
        rb_raise(rb_eTypeError, "unexpected type %V", rb_obj_class(value));
}

extern uint32_t nat_cext_optional_conversion(void *, VALUE, const char *, VALUE *);

static bool conversion_type_matches(VALUE value, int type, const char *name) {
    if (!RB_TYPE_P(value, type))
        return false;
    return type != T_DATA || strcmp(name, "Proc") != 0 || rb_obj_is_kind_of(value, nat_c_core_class("Proc"));
}

VALUE rb_convert_type(VALUE value, int type, const char *name, const char *method) {
    if (conversion_type_matches(value, type, name))
        return value;
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_optional_conversion(nat_c_extension_env(), value, method, &result);
    nat_rust_gc_lock();
    VALUE converted = nat_c_extension_outcome(status, result);
    if (!conversion_type_matches(converted, type, name))
        rb_raise(rb_eTypeError, "can't convert %V to %s", rb_obj_class(value), name);
    return converted;
}

static VALUE box_integer(uint64_t magnitude, bool negative) {
    VALUE result;
    uint32_t status = nat_cext_integer(magnitude, negative, &result);
    return nat_c_extension_outcome(status, result);
}
VALUE nat_c_signed(int64_t value) {
    return box_integer(value < 0 ? -(uint64_t)value : (uint64_t)value, value < 0);
}
VALUE nat_c_unsigned(uint64_t value) { return box_integer(value, false); }

long nat_c_to_long(VALUE value) {
    VALUE result;
    int64_t integer;
    uint32_t status = nat_cext_long(nat_c_extension_env(), value, &integer, &result);
    nat_c_extension_outcome(status, result);
    return integer;
}

VALUE rb_float_new(double value) {
    VALUE result;
    uint32_t status = nat_cext_float(value, &result);
    return nat_c_extension_outcome(status, result);
}

double rb_cstr_to_dbl(const char *text, int strict) {
    char *end;
    double number = strtod(text, &end);
    if (strict && (end == text || *end))
        rb_raise(rb_eArgError, "invalid value for Float(): %s", text);
    return number;
}

VALUE rb_cstr_to_inum(const char *text, int base, int strict) {
    VALUE string = rb_str_new2(text);
    if (strict)
        return rb_funcall(rb_mKernel, rb_intern("Integer"), 2, string, LONG2FIX(base));
    return rb_funcall(string, rb_intern("to_i"), 1, LONG2FIX(base));
}

VALUE rb_ary_new_from_values(long length, const VALUE *values) {
    VALUE result;
    uint32_t status = nat_cext_array(length, values, &result);
    return nat_c_extension_outcome(status, result);
}

VALUE rb_hash_new(void) {
    VALUE result;
    uint32_t status = nat_cext_hash(&result);
    return nat_c_extension_outcome(status, result);
}

extern uint32_t nat_cext_hash_store(void *, VALUE, VALUE, VALUE, VALUE *);

VALUE rb_hash_aset(VALUE hash, VALUE key, VALUE value) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_hash_store(nat_c_extension_env(), hash, key, value, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

typedef struct {
    int (*callback)(VALUE, VALUE, VALUE);
    VALUE argument;
    VALUE key;
    VALUE value;
} HashVisit;

static VALUE dispatch_hash_visit(VALUE raw) {
    HashVisit *visit = (HashVisit *)(uintptr_t)raw;
    return visit->callback(visit->key, visit->value, visit->argument) == ST_CONTINUE ? Qfalse : Qtrue;
}

// Catch exits here, above the Rust iterator, so its iteration guard is dropped.
uint32_t nat_cext_visit_hash_entry(VALUE key, VALUE value, void *context, VALUE *payload) {
    HashVisit *visit = context;
    visit->key = key;
    visit->value = value;
    int state;
    VALUE result = nat_c_extension_protect(dispatch_hash_visit, (VALUE)(uintptr_t)visit, &state);
    *payload = state ? rb_errinfo() : result;
    return state;
}

extern uint32_t nat_cext_hash_foreach(void *, VALUE, void *, VALUE *);

void rb_hash_foreach(VALUE hash, int (*callback)(VALUE, VALUE, VALUE), VALUE argument) {
    HashVisit visit = { .callback = callback, .argument = argument };
    VALUE payload;
    uint32_t status = nat_cext_hash_foreach(nat_c_extension_env(), hash, &visit, &payload);
    nat_c_extension_outcome(status, payload);
}

static VALUE new_string(const char *bytes, long length, int encoding) {
    if (length < 0)
        rb_raise(rb_eArgError, "negative string length");
    VALUE result;
    uint32_t status = nat_cext_string(bytes, length, encoding, &result);
    return nat_c_extension_outcome(status, result);
}
VALUE rb_str_new(const char *bytes, long length) { return new_string(bytes, length, rb_ascii8bit_encindex()); }
VALUE rb_str_new2(const char *text) { return rb_str_new(text, strlen(text)); }
VALUE rb_utf8_str_new(const char *bytes, long length) { return new_string(bytes, length, rb_utf8_encindex()); }
VALUE rb_str_buf_new(long capacity) { return rb_str_new(NULL, capacity); }
VALUE rb_str_tmp_new(long length) { return rb_str_new(NULL, length); }
extern uint32_t nat_cext_string_dup(VALUE, bool, VALUE *);

static VALUE copy_string(VALUE value, bool frozen) {
    VALUE result;
    uint32_t status = nat_cext_string_dup(value, frozen, &result);
    return nat_c_extension_outcome(status, result);
}
VALUE rb_str_dup(VALUE value) { return copy_string(value, false); }
VALUE rb_str_new_shared(VALUE value) { return copy_string(value, false); }
VALUE rb_str_new_frozen(VALUE value) { return copy_string(value, true); }
VALUE rb_str_freeze(VALUE value) { return rb_obj_freeze(value); }
VALUE rb_str_intern(VALUE value) { return rb_funcall(value, rb_intern("to_sym"), 0); }
VALUE rb_sym2str(VALUE value) { return rb_funcall(value, rb_intern("name"), 0); }
VALUE rb_string_value(VALUE *value) { return *value = rb_convert_type(*value, T_STRING, "String", "to_str"); }
VALUE rb_str_append(VALUE string, VALUE suffix) { return rb_funcall(string, rb_intern("<<"), 1, suffix); }
VALUE rb_str_concat(VALUE string, VALUE suffix) { return rb_str_append(string, suffix); }
VALUE rb_str_substr(VALUE value, long start, long length) {
    return rb_funcall(value, rb_intern("[]"), 2, LONG2NUM(start), LONG2NUM(length));
}
void rb_str_modify(VALUE value) { rb_check_frozen(value); }

VALUE rb_inspect(VALUE value) { return rb_funcall(value, rb_intern("inspect"), 0); }

extern uint32_t nat_cext_call_proc(void *, VALUE, size_t, const VALUE *, VALUE *);

VALUE rb_proc_call_with_block(VALUE value, int argc, const VALUE *argv, VALUE block) {
    if (!NIL_P(block))
        abort();
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_call_proc(nat_c_extension_env(), value, argc, argv, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}
VALUE rb_io_write(VALUE io, VALUE string) { return rb_funcall(io, rb_intern("write"), 1, string); }
VALUE rb_io_flush(VALUE io) { return rb_funcall(io, rb_intern("flush"), 0); }

VALUE rb_ensure(NatCProtected body, VALUE argument, NatCProtected cleanup, VALUE data) {
    int state;
    VALUE value = rb_protect(body, argument, &state);
    VALUE error = rb_errinfo();
    cleanup(data);
    if (state)
        nat_c_extension_jump(state, error);
    return value;
}

VALUE rb_rescue(NatCProtected body, VALUE argument, VALUE (*rescue)(VALUE, VALUE), VALUE data) {
    int state;
    VALUE value = rb_protect(body, argument, &state);
    if (!state)
        return value;
    VALUE error = rb_errinfo();
    if (state != 1 || !rb_obj_is_kind_of(error, nat_c_core_class("StandardError")))
        nat_c_extension_jump(state, error);
    rb_set_errinfo(Qnil);
    return rescue(data, error);
}

VALUE rb_exc_new_str(VALUE klass, VALUE message) {
    return rb_class_new_instance(1, &message, klass);
}

// Keep the public va_list signature across platforms. va_arg advances args.
// NOLINTNEXTLINE(readability-non-const-parameter)
VALUE rb_vsprintf(const char *format, va_list args) {
    volatile VALUE result = rb_utf8_str_new("", 0);
    while (*format) {
        const char *percent = strchr(format, '%');
        if (!percent) {
            rb_str_append(result, rb_utf8_str_new(format, strlen(format)));
            break;
        }
        rb_str_append(result, rb_utf8_str_new(format, percent - format));
        format = percent + 1;
        VALUE part;
        char number[32];
        if (*format == 'V') {
            part = rb_funcall(va_arg(args, VALUE), rb_intern("to_s"), 0);
        } else if (*format == 's') {
            const char *text = va_arg(args, const char *);
            part = rb_utf8_str_new(text, strlen(text));
        } else if (*format == 'l' && format[1] == 'd') {
            // A signed 64-bit decimal, with its sign and NUL, fits in number.
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%ld", va_arg(args, long));
            part = rb_utf8_str_new(number, length);
            format++;
        } else if (*format == 'd') {
            // The buffer also fits the widest supported int.
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%d", va_arg(args, int));
            part = rb_utf8_str_new(number, length);
        } else if (*format == '%') {
            part = rb_utf8_str_new("%", 1);
        } else {
            abort();
        }
        rb_str_append(result, part);
        format++;
    }
    return result;
}

VALUE rb_sprintf(const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE result = rb_vsprintf(format, args);
    va_end(args);
    return result;
}

VALUE rb_enc_sprintf(rb_encoding *encoding, const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE result = rb_vsprintf(format, args);
    va_end(args);
    return result;
}

VALUE rb_str_catf(VALUE value, const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE suffix = rb_vsprintf(format, args);
    va_end(args);
    return rb_str_append(value, suffix);
}

_Noreturn void rb_raise(VALUE klass, const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    rb_exc_raise(rb_exc_new_str(klass, message));
}

void rb_warn(const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    rb_funcall(rb_mKernel, rb_intern("warn"), 1, message);
}

int rb_check_arity(int argc, int min, int max) {
    if (argc < min || (max >= 0 && argc > max))
        rb_raise(rb_eArgError, "wrong number of arguments (given %d, expected %d)", argc, min);
    return argc;
}

void ruby_xfree(void *pointer) { free(pointer); }

void *ruby_xrealloc2(void *pointer, size_t count, size_t size) {
    if (size && count > SIZE_MAX / size)
        rb_raise(nat_c_core_class("NoMemoryError"), "C extension buffer size overflow");
    size_t bytes = count * size;
    void *result = realloc(pointer, bytes ? bytes : 1);
    if (!result)
        rb_raise(nat_c_core_class("NoMemoryError"), "failed to allocate C extension buffer");
    return result;
}

typedef struct {
    size_t word_count;
    uintptr_t words[];
} TempBuffer;

extern void nat_rust_mark_words(void *, const uintptr_t *, size_t);

static void mark_temp_buffer(void *pointer) {
    TempBuffer *buffer = pointer;
    nat_rust_mark_words(mark_visitor, buffer->words, buffer->word_count);
}

static const rb_data_type_t tmp_type = {
    .wrap_struct_name = "temporary C buffer",
    .function = { .dmark = mark_temp_buffer, .dfree = RUBY_DEFAULT_FREE },
};

void *nat_c_alloc_tmp(VALUE *owner, size_t count, size_t size) {
    if (size && count > (SIZE_MAX - sizeof(TempBuffer)) / size)
        rb_raise(nat_c_core_class("NoMemoryError"), "temporary C buffer is too large");
    size_t bytes = count * size;
    void *data;
    *owner = nat_c_data_make(Qfalse, &tmp_type, sizeof(TempBuffer) + bytes, &data);
    TempBuffer *buffer = data;
    buffer->word_count = bytes / sizeof(uintptr_t);
    return buffer->words;
}

void nat_c_free_tmp(VALUE *owner) {
    WrappedData *wrapped = nat_c_extension_data(*owner);
    free(wrapped->data);
    wrapped->data = NULL;
    *owner = Qnil;
}
