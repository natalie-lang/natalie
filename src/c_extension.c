// Keep the C extension ABI in one archive member so statically linked hosts
// also export entry points first needed by a library they load later.
#include "../include/natalie/cext/ruby.h"
#include "../include/natalie/cext/ruby/encoding.h"
#include "../include/natalie/cext/ruby/io.h"
#include "../include/natalie/cext/ruby/thread.h"
#include "../include/natalie/cext/ruby/util.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <setjmp.h>
#include <stdlib.h>
#include <unistd.h>

typedef struct {
    void *(*function)(void *);
    void *argument;
    rb_unblock_function_t *unblock;
    void *unblock_argument;
} BlockingCall;

typedef struct {
    void *env;
    jmp_buf *target;
    const NatCRequire *requires;
    size_t require_count;
    NatCValue error;
    uint32_t status;
    NatCValue receiver;
    bool keywords;
    const BlockingCall *blocking;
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
    _longjmp(*frame->target, 1);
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
    // Like MRI, leave the thread signal mask alone across extension calls.
    if (_setjmp(target) != 0) {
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

extern uint32_t nat_cext_check_interrupts(void *, VALUE *);
extern uint64_t nat_cext_interrupt_generation(void);
extern void nat_cext_set_native_blocking(bool, rb_unblock_function_t *, void *, uint64_t);

extern void *nat_rust_thread_current(void);
VALUE rb_thread_current(void) { return (VALUE)(uintptr_t)nat_rust_thread_current(); }

extern void nat_thread_interrupt_io(void *handle);

void rb_thread_check_ints(void) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_check_interrupts(nat_c_extension_env(), &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
}

static void set_blocking(const BlockingCall *call, uint64_t generation) {
    current_frame()->blocking = call;
    nat_cext_set_native_blocking(call != NULL, call ? call->unblock : NULL, call ? call->unblock_argument : NULL, generation);
}

static VALUE call_native(VALUE raw) {
    const BlockingCall *call = (const BlockingCall *)(uintptr_t)raw;
    return (VALUE)(uintptr_t)call->function(call->argument);
}

void *rb_thread_call_without_gvl(void *(*function)(void *), void *argument,
    rb_unblock_function_t *unblock, void *unblock_argument) {
    if (current_frame()->blocking)
        abort();
    uint64_t generation = nat_cext_interrupt_generation();
    rb_thread_check_ints();
    pthread_t self;
    if (unblock == RUBY_UBF_IO) {
        self = pthread_self();
        unblock = nat_thread_interrupt_io;
        unblock_argument = &self;
    }
    BlockingCall call = { function, argument, unblock, unblock_argument };
    int state;
    nat_rust_gc_unlock();
    set_blocking(&call, generation);
    // A signal delivered during registration cannot wake a future syscall.
    // Check for a pending exception before entering the extension in that case.
    while (unblock == nat_thread_interrupt_io && generation != nat_cext_interrupt_generation()) {
        set_blocking(NULL, 0);
        nat_rust_gc_lock();
        generation = nat_cext_interrupt_generation();
        rb_thread_check_ints();
        nat_rust_gc_unlock();
        set_blocking(&call, generation);
    }
    VALUE result = nat_c_extension_protect(call_native, (VALUE)(uintptr_t)&call, &state);
    int saved_errno = errno;
    set_blocking(NULL, 0);
    nat_rust_gc_lock();
    if (state)
        nat_c_extension_jump(state, nat_c_extension_error());
    rb_thread_check_ints();
    errno = saved_errno;
    return (void *)(uintptr_t)result;
}

int ruby_thread_has_gvl_p(void) {
    const ExtensionFrame *frame = *nat_c_extension_frame_slot();
    return frame && !frame->blocking;
}

void *rb_thread_call_with_gvl(void *(*function)(void *), void *argument) {
    const BlockingCall *blocking = current_frame()->blocking;
    if (!blocking)
        return function(argument);

    BlockingCall call = { .function = function, .argument = argument };
    int state;
    uint64_t generation = nat_cext_interrupt_generation();
    set_blocking(NULL, 0);
    nat_rust_gc_lock();
    VALUE result = nat_c_extension_protect(call_native, (VALUE)(uintptr_t)&call, &state);
    int saved_errno = errno;
    nat_rust_gc_unlock();
    set_blocking(blocking, generation);
    if (state)
        nat_c_extension_jump(state, nat_c_extension_error());
    errno = saved_errno;
    return (void *)(uintptr_t)result;
}

typedef struct {
    void *function;
    size_t argc;
    const NatCValue *argv;
    int arity;
    NatCValue self;
    bool keywords;
    VALUE block_argument;
} ExtensionCall;

static NatCValue dispatch(NatCValue raw) {
    const ExtensionCall *call = (const ExtensionCall *)(uintptr_t)raw;
    switch (call->arity) {
    case -4:
        return ((rb_block_call_func_t)call->function)(call->argc ? call->argv[0] : Qnil, call->self,
            (int)call->argc, call->argv, call->block_argument);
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
    case 4:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2], call->argv[3]);
    case 5:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2], call->argv[3], call->argv[4]);
    case 6:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2], call->argv[3], call->argv[4], call->argv[5]);
    case 7:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2], call->argv[3], call->argv[4], call->argv[5], call->argv[6]);
    case 8:
        return ((NatCValue (*)(NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue, NatCValue))call->function)(
            call->self, call->argv[0], call->argv[1], call->argv[2], call->argv[3], call->argv[4], call->argv[5], call->argv[6], call->argv[7]);
    default:
        abort();
    }
}

static uint32_t invoke(void *env, const ExtensionCall *call, const NatCRequire *requires,
    size_t require_count, NatCValue *payload) {
    ExtensionFrame frame = { .env = env, .requires = requires, .require_count = require_count, .error = Qnil, .receiver = call->self, .keywords = call->keywords };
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
    size_t argc, const NatCValue *argv, bool keywords, NatCValue *payload) {
    ExtensionCall call = { .function = function, .argc = argc, .argv = argv, .arity = arity, .self = self, .keywords = keywords };
    return invoke(env, &call, NULL, 0, payload);
}

uint32_t nat_c_extension_load(void *env, NatCInitializer init, const NatCRequire *requires,
    size_t require_count, NatCValue *payload) {
    ExtensionCall call = { .function = (void *)init, .arity = -3, .self = Qnil };
    return invoke(env, &call, requires, require_count, payload);
}

uint32_t nat_cext_invoke_block(void *env, rb_block_call_func_t function, VALUE data,
    size_t argc, const VALUE *argv, VALUE block_argument, VALUE *payload) {
    ExtensionCall call = { .function = (void *)function, .argc = argc, .argv = argv, .arity = -4, .self = data, .block_argument = block_argument };
    return invoke(env, &call, NULL, 0, payload);
}

extern uint32_t nat_cext_block_call(void *, VALUE, ID, size_t, const VALUE *, rb_block_call_func_t, VALUE, bool, VALUE *);

extern uint32_t nat_cext_block_proc(void *, VALUE *);

VALUE rb_block_proc(void) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_block_proc(nat_c_extension_env(), &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_block_call_kw(VALUE receiver, ID method, int argc, const VALUE *argv, rb_block_call_func_t callback, VALUE data, int keywords) {
    VALUE payload;
    bool pass_keywords = argc > 0 && (keywords == RB_PASS_CALLED_KEYWORDS ? current_frame()->keywords : keywords != 0);
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_block_call(nat_c_extension_env(), receiver, method, argc, argv, callback, data, pass_keywords, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_block_call(VALUE receiver, ID method, int argc, const VALUE *argv, rb_block_call_func_t callback, VALUE data) {
    return rb_block_call_kw(receiver, method, argc, argv, callback, data, RB_NO_KEYWORDS);
}

VALUE rb_catch_obj(VALUE tag, rb_block_call_func_t callback, VALUE data) {
    return rb_block_call(rb_mKernel, rb_intern("catch"), 1, &tag, callback, data);
}

extern uint32_t nat_cext_throw(void *, VALUE, VALUE, VALUE *);

_Noreturn void rb_throw_obj(VALUE tag, VALUE value) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_throw(nat_c_extension_env(), tag, value, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
    abort();
}

VALUE rb_catch(const char *tag, rb_block_call_func_t callback, VALUE data) {
    return tag ? rb_catch_obj(ID2SYM(rb_intern(tag)), callback, data)
               : rb_block_call(rb_mKernel, rb_intern("catch"), 0, NULL, callback, data);
}

extern uint32_t nat_cext_iter_break(void *, VALUE, VALUE *);

_Noreturn void rb_iter_break_value(VALUE value) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_iter_break(nat_c_extension_env(), value, &payload);
    nat_rust_gc_lock();
    nat_c_extension_jump(status, payload);
}

_Noreturn void rb_iter_break(void) { rb_iter_break_value(Qnil); }

extern uint32_t nat_llvm_load_checked(void *, const char *, NatCFileBody, int, VALUE *);

VALUE rb_mutex_new(void) {
    return rb_class_new_instance(0, NULL, nat_c_core_class("Mutex"));
}

static VALUE unlock_mutex(VALUE mutex) {
    return rb_funcallv(mutex, rb_intern("unlock"), 0, NULL);
}

VALUE rb_mutex_synchronize(VALUE mutex, VALUE (*function)(VALUE), VALUE argument) {
    rb_funcallv(mutex, rb_intern("lock"), 0, NULL);
    return rb_ensure(function, argument, unlock_mutex, mutex);
}

VALUE rb_require(const char *feature) {
    ExtensionFrame *frame = current_frame();
    for (size_t i = 0; i < frame->require_count; i++) {
        const NatCRequire *dependency = &frame->requires[i];
        if (strcmp(feature, dependency->feature) != 0)
            continue;
        VALUE payload;
        nat_rust_gc_unlock();
        uint32_t status = nat_llvm_load_checked(frame->env, dependency->path, dependency->body, 1, &payload);
        nat_rust_gc_lock();
        return nat_c_extension_outcome(status, payload);
    }
    rb_raise(nat_c_core_class("LoadError"), "C extension dependency was not declared: %s", feature);
}

extern uint32_t nat_c_extension_define_method(void *, NatCValue, const char *, void *, int,
    uint32_t, _Bool, NatCValue *);
extern uint32_t nat_c_extension_intern(const char *, NatCValue *);
extern uint32_t nat_c_extension_send(void *, NatCValue, NatCValue, size_t, const NatCValue *, bool, NatCValue *);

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

extern uint32_t nat_cext_check_funcall(void *, VALUE, ID, size_t, const VALUE *, VALUE *);

VALUE rb_check_funcall(VALUE receiver, ID name, int argc, const VALUE *argv) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_check_funcall(nat_c_extension_env(), receiver, name, argc, argv, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_funcallv_kw(VALUE receiver, ID name, int argc, const VALUE *argv, int keywords) {
    if (name > 0 && name < 128) {
        const char operator[] = { (char)name, '\0' };
        name = rb_intern(operator);
    }
    NatCValue payload;
    bool pass_keywords = argc > 0 && (keywords == RB_PASS_CALLED_KEYWORDS ? current_frame()->keywords : keywords != 0);
    nat_rust_gc_unlock();
    uint32_t status = nat_c_extension_send(nat_c_extension_env(), receiver, name, argc, argv, pass_keywords, &payload);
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

void rb_define_protected_method(VALUE owner, const char *name, void *function, int arity) {
    nat_c_define_method(owner, name, function, arity, 1, 0);
}

void rb_define_singleton_method(VALUE owner, const char *name, void *function, int arity) {
    nat_c_define_method(owner, name, function, arity, 2, 1);
}

VALUE rb_apply(VALUE receiver, ID name, VALUE args) {
    return rb_funcallv(receiver, name, RARRAY_LENINT(args), RARRAY_CONST_PTR(args));
}

VALUE rb_funcallv(VALUE receiver, ID name, int argc, const VALUE *argv) {
    return rb_funcallv_kw(receiver, name, argc, argv, 0);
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

extern uint32_t nat_cext_super(void *, VALUE, size_t, const VALUE *, VALUE *);

VALUE rb_call_super(int argc, const VALUE *argv) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_super(nat_c_extension_env(), current_frame()->receiver, argc, argv, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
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

_Noreturn void rb_sys_fail(const char *message) {
    rb_syserr_fail(errno, message);
}

_Noreturn void rb_syserr_fail(int code, const char *message) {
    rb_syserr_fail_str(code, message ? rb_str_new_cstr(message) : Qnil);
}

_Noreturn void rb_syserr_fail_str(int code, VALUE message) {
    VALUE klass = nat_c_core_class("SystemCallError");
    ID exception = rb_intern("exception");
    VALUE error = !NIL_P(message) ? rb_funcall(klass, exception, 2, message, INT2NUM(code))
                                  : rb_funcall(klass, exception, 1, INT2NUM(code));
    rb_exc_raise(error);
}

_Noreturn void rb_eof_error(void) { rb_raise(nat_c_core_class("EOFError"), "end of file reached"); }
_Noreturn void rb_bug(const char *format, ...) {
    fputs("[BUG] ", stderr);
    va_list arguments;
    va_start(arguments, format);
    vfprintf(stderr, format, arguments);
    va_end(arguments);
    fputc('\n', stderr);
    abort();
}
_Noreturn void rb_notimplement(void) { rb_raise(nat_c_core_class("NotImplementedError"), "operation is not implemented"); }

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
extern void nat_rust_visit_value(void *, VALUE);

static VALUE undefined_allocator(VALUE klass) {
    rb_raise(rb_eTypeError, "allocator undefined for %V", klass);
}

void rb_undef_alloc_func(VALUE owner) {
    rb_define_alloc_func(owner, undefined_allocator);
}

void rb_define_attr(VALUE owner, const char *name, int read, int write) {
    if (!read && !write)
        return;
    const char *method = read ? (write ? "attr_accessor" : "attr_reader") : "attr_writer";
    rb_funcall(owner, rb_intern(method), 1, ID2SYM(rb_intern(name)));
}

void rb_define_alloc_func(VALUE owner, rb_alloc_func_t allocate) {
    VALUE payload;
    uint32_t status = nat_c_extension_set_allocator(nat_c_extension_env(), owner, (void *)allocate, &payload);
    nat_c_extension_outcome(status, payload);
}

typedef struct {
    const rb_data_type_t *type;
    void *data;
    VALUE flags;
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
    *data = calloc(1, size ? size : 1);
    if (!*data)
        rb_memerror();
    return nat_c_data_wrap(klass, type, *data);
}

VALUE nat_c_data_wrap(VALUE klass, const rb_data_type_t *type, void *data) {
    WrappedData *wrapped = malloc(sizeof(*wrapped));
    if (!wrapped)
        rb_memerror();
    *wrapped = (WrappedData) { .type = type, .data = data };
    VALUE payload;
    uint32_t status = nat_c_extension_wrap_data(nat_c_extension_env(), klass, wrapped, &payload);
    if (status)
        nat_c_extension_drop_data(wrapped);
    return nat_c_extension_outcome(status, payload);
}

int rb_typeddata_is_kind_of(VALUE value, const rb_data_type_t *type) {
    WrappedData *wrapped = nat_c_extension_data(value);
    if (wrapped) {
        for (const rb_data_type_t *descriptor = wrapped->type; descriptor; descriptor = descriptor->parent) {
            if (descriptor == type)
                return true;
        }
    }

    return false;
}

void **nat_c_data_pointer(VALUE value) {
    WrappedData *wrapped = nat_c_extension_data(value);
    if (!wrapped)
        rb_raise(rb_eTypeError, "wrong C extension data type");
    return &wrapped->data;
}

VALUE *nat_c_data_flags(VALUE value) {
    WrappedData *wrapped = nat_c_extension_data(value);
    if (!wrapped)
        rb_raise(rb_eTypeError, "wrong C extension data type");
    return &wrapped->flags;
}

void *rb_check_typeddata(VALUE value, const rb_data_type_t *type) {
    if (rb_typeddata_is_kind_of(value, type))
        return DATA_PTR(value);
    rb_raise(rb_eTypeError, "wrong argument type %" PRIsVALUE " (expected %s)", rb_obj_class(value), type->wrap_struct_name);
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

void *ruby_xcalloc(size_t count, size_t size) {
    void *memory = count && size ? calloc(count, size) : calloc(1, 1);
    if (!memory)
        rb_memerror();
    return memory;
}

void rb_global_variable(VALUE *value) {
    rb_gc_register_address(value);
}

void rb_extend_object(VALUE object, VALUE module) {
    rb_funcall(module, rb_intern("extend_object"), 1, object);
}

VALUE rb_f_sprintf(int argc, const VALUE *argv) {
    rb_check_arity(argc, 1, UNLIMITED_ARGUMENTS);
    VALUE format = argv[0];
    StringValue(format);
    return rb_str_format(argc - 1, argv + 1, format);
}

void rb_include_module(VALUE owner, VALUE module) {
    rb_funcall(owner, rb_intern("include"), 1, module);
}

void rb_undef_method(VALUE owner, const char *name) {
    rb_funcall(owner, rb_intern("undef_method"), 1, ID2SYM(rb_intern(name)));
}

extern uint32_t nat_cext_core_class(void *, const char *, VALUE *);
extern uint32_t nat_cext_define_type(void *, VALUE, VALUE, VALUE, bool, VALUE *);
extern uint32_t nat_cext_alias(void *, VALUE, VALUE, VALUE, VALUE *);
extern uint32_t nat_cext_integer(uint64_t, bool, VALUE *);
extern uint32_t nat_cext_long(void *, VALUE, int64_t *, VALUE *);
extern uint32_t nat_cext_unsigned_integer(void *, VALUE, unsigned int, uint64_t *, VALUE *);
extern uint32_t nat_cext_float(double, VALUE *);
extern uint32_t nat_cext_array(size_t, const VALUE *, VALUE *);
extern uint32_t nat_cext_hash(VALUE *);
extern uint32_t nat_cext_string(const char *, size_t, int, VALUE *);

#include "../include/natalie/cext/ruby/encoding.h"
#include "../include/natalie/cext/ruby/re.h"

extern rb_encoding *nat_cext_encoding_get(void *, VALUE);
extern int nat_cext_encoding_index(const rb_encoding *);
extern OnigEncoding nat_cext_onig_encoding(const rb_encoding *);
extern uint32_t nat_cext_encoding_check(void *, VALUE, VALUE, VALUE *);
extern uint32_t nat_cext_require_asciicompat(void *, VALUE, VALUE *);
extern size_t nat_cext_encoding_mbclen(const char *, size_t, const rb_encoding *);
extern size_t nat_cext_encoding_strlen(const char *, size_t, const rb_encoding *);
extern long nat_cext_memsearch(const void *, size_t, const void *, size_t);

rb_encoding *rb_enc_get(VALUE value) { return nat_cext_encoding_get(nat_c_extension_env(), value); }
int rb_enc_get_index(VALUE value) { return nat_cext_encoding_index(rb_enc_get(value)); }
int rb_to_encoding_index(VALUE value) { return nat_cext_encoding_index(rb_find_encoding(value)); }
rb_encoding *rb_default_internal_encoding(void) {
    VALUE value = rb_funcall(nat_c_core_class("Encoding"), rb_intern("default_internal"), 0);
    return NIL_P(value) ? NULL : (rb_encoding *)(uintptr_t)value;
}
VALUE rb_str_export_to_enc(VALUE value, rb_encoding *encoding) {
    return rb_enc_get(value) == encoding ? value : rb_funcall(value, rb_intern("encode"), 1, rb_enc_from_encoding(encoding));
}

rb_encoding *rb_enc_check(VALUE left, VALUE right) {
    VALUE result;
    uint32_t status = nat_cext_encoding_check(nat_c_extension_env(), left, right, &result);
    return (rb_encoding *)(uintptr_t)nat_c_extension_outcome(status, result);
}

void rb_enc_copy(VALUE destination, VALUE source) {
    rb_enc_associate_index(destination, nat_cext_encoding_index(rb_enc_get(source)));
}

int rb_enc_mbclen(const char *start, const char *end, rb_encoding *encoding) {
    return start < end ? (int)nat_cext_encoding_mbclen(start, end - start, encoding) : 0;
}

long rb_enc_strlen(const char *start, const char *end, rb_encoding *encoding) {
    return start < end ? (long)nat_cext_encoding_strlen(start, end - start, encoding) : 0;
}

extern uint32_t nat_cext_codepoint(void *, const char *, size_t, const rb_encoding *, int *, VALUE *);
unsigned int rb_enc_codepoint_len(const char *start, const char *end, int *length, rb_encoding *encoding) {
    VALUE code;
    int size;
    uint32_t status = nat_cext_codepoint(nat_c_extension_env(), start, end - start, encoding, &size, &code);
    unsigned int result = (unsigned int)nat_c_extension_outcome(status, code);
    if (length)
        *length = size;
    return result;
}

long rb_memsearch(const void *needle, long needle_length, const void *haystack, long haystack_length, rb_encoding *encoding) {
    if (needle_length <= 0)
        return 0;
    if (needle_length > haystack_length)
        return -1;

    int width = ONIGENC_MBC_MINLEN(nat_cext_onig_encoding(encoding));
    if (width == 1 || needle_length == 1)
        return nat_cext_memsearch(needle, needle_length, haystack, haystack_length);

    for (long offset = 0; offset <= haystack_length - needle_length; offset += width) {
        if (!memcmp(needle, (const char *)haystack + offset, needle_length))
            return offset;
    }
    return -1;
}

void rb_must_asciicompat(VALUE value) {
    VALUE result;
    uint32_t status = nat_cext_require_asciicompat(nat_c_extension_env(), value, &result);
    nat_c_extension_outcome(status, result);
}

typedef struct {
    NatCRegexpMatch match;
    VALUE string;
    void *args;
    OnigRegion *region;
    regex_t *compiled;
    OnigPosition result;
    int state;
} RegexpCall;

static VALUE dispatch_regexp_match(VALUE raw) {
    RegexpCall *call = (RegexpCall *)(uintptr_t)raw;
    call->result = call->match(call->compiled, call->string, call->region, call->args);
    return Qnil;
}

static void invoke_regexp_match(regex_t *compiled, void *context) {
    RegexpCall *call = context;
    call->compiled = compiled;
    // Catch an exit before returning through the Rust owner of the regexp.
    rb_protect(dispatch_regexp_match, (VALUE)(uintptr_t)call, &call->state);
}

extern uint32_t nat_cext_regexp_match(void *, VALUE, VALUE, void *, void (*)(regex_t *, void *), VALUE *);

OnigPosition rb_reg_onig_match(VALUE regexp, VALUE string, NatCRegexpMatch match, void *args, OnigRegion *region) {
    RegexpCall call = { .match = match, .string = string, .args = args, .region = region };
    VALUE result;
    uint32_t status = nat_cext_regexp_match(nat_c_extension_env(), regexp, string, &call, invoke_regexp_match, &result);
    nat_c_extension_outcome(status, result);
    if (call.state)
        rb_jump_tag(call.state);
    if (call.result < 0) {
        onig_region_free(region, 0);
        if (call.result != ONIG_MISMATCH) {
            OnigUChar message[ONIG_MAX_ERROR_MESSAGE_LEN];
            onig_error_code_to_str(message, call.result);
            rb_raise(nat_c_core_class("RegexpError"), "%s", (const char *)message);
        }
    }
    return call.result;
}

int rb_reg_region_copy(OnigRegion *to, const OnigRegion *from) {
    int status = onig_region_resize(to, from->num_regs);
    if (!status)
        onig_region_copy(to, from);
    return status;
}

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
VALUE rb_define_class(const char *name, VALUE superclass) { return rb_define_class_under(rb_cObject, name, superclass); }
VALUE rb_define_class_under(VALUE parent, const char *name, VALUE superclass) {
    return define_type(parent, name, superclass, false);
}

VALUE rb_class_inherited_p(VALUE child, VALUE parent) { return rb_funcall(child, rb_intern("<="), 1, parent); }

void rb_alias(VALUE owner, ID alias, ID name) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_alias(nat_c_extension_env(), owner, alias, name, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

void rb_define_alias(VALUE owner, const char *alias, const char *name) {
    if (strcmp(alias, name))
        rb_alias(owner, rb_intern(alias), rb_intern(name));
}

VALUE rb_const_get(VALUE parent, ID name) { return rb_funcall(parent, rb_intern("const_get"), 1, name); }
VALUE rb_const_get_at(VALUE parent, ID name) { return rb_funcall(parent, rb_intern("const_get"), 2, name, Qfalse); }
VALUE rb_obj_alloc(VALUE klass) { return rb_funcall(klass, rb_intern("allocate"), 0); }
VALUE rb_obj_dup(VALUE value) { return rb_funcallv(value, rb_intern("dup"), 0, NULL); }
static VALUE new_struct(va_list args) {
    volatile VALUE members = rb_ary_new();
    const char *member;
    while ((member = va_arg(args, const char *)))
        rb_ary_push(members, ID2SYM(rb_intern(member)));
    long count = RARRAY_LEN(members);
    VALUE temporary;
    VALUE *values = ALLOCV_N(VALUE, temporary, count);
    for (long index = 0; index < count; index++)
        values[index] = RARRAY_AREF(members, index);
    VALUE klass = rb_funcallv(rb_cStruct, rb_intern("new"), count, values);
    ALLOCV_END(temporary);
    return klass;
}

VALUE rb_struct_define_under(VALUE owner, const char *name, ...) {
    va_list args;
    va_start(args, name);
    VALUE klass = new_struct(args);
    va_end(args);
    rb_define_const(owner, name, klass);
    return klass;
}

VALUE rb_struct_define(const char *name, ...) {
    va_list args;
    va_start(args, name);
    VALUE klass = new_struct(args);
    va_end(args);
    if (name)
        rb_define_const(rb_cStruct, name, klass);
    return klass;
}

VALUE rb_struct_new(VALUE klass, ...) {
    volatile VALUE members = rb_funcall(klass, rb_intern("members"), 0);
    long count = RARRAY_LEN(members);
    VALUE temporary;
    VALUE *values = ALLOCV_N(VALUE, temporary, count);
    va_list args;
    va_start(args, klass);
    for (long index = 0; index < count; index++)
        values[index] = va_arg(args, VALUE);
    va_end(args);
    VALUE result = rb_class_new_instance(count, values, klass);
    ALLOCV_END(temporary);
    return result;
}

VALUE rb_f_notimplement(int argc, const VALUE *argv, VALUE receiver) {
    (void)argc;
    (void)argv;
    (void)receiver;
    rb_notimplement();
}

VALUE rb_ary_dup(VALUE array) {
    VALUE copy = rb_ary_new_from_values(RARRAY_LEN(array), RARRAY_CONST_PTR(array));
    RB_GC_GUARD(array);
    return copy;
}

VALUE rb_singleton_class(VALUE value) {
    return rb_funcallv(value, rb_intern("singleton_class"), 0, NULL);
}

VALUE rb_ary_includes(VALUE array, VALUE value) {
    for (long i = 0; i < RARRAY_LEN(array); ++i) {
        VALUE item = rb_ary_entry(array, i);
        if (item == value || RTEST(rb_funcall(item, rb_intern("=="), 1, value)))
            return Qtrue;
    }
    return Qfalse;
}

VALUE rb_ary_entry(VALUE array, long index) {
    long length = RARRAY_LEN(array);
    if (index < 0)
        index += length;
    return index < 0 || index >= length ? Qnil : RARRAY_AREF(array, index);
}

extern uint32_t nat_cext_array_subseq(void *, VALUE, long, long, VALUE *);
extern uint32_t nat_cext_array_pop(void *, VALUE, VALUE *);
extern uint32_t nat_cext_array_join(void *, VALUE, VALUE, VALUE *);
extern uint32_t nat_cext_array_delete_at(void *, VALUE, long, VALUE *);

VALUE rb_ary_delete(VALUE array, VALUE item) {
    return rb_funcall(array, rb_intern("delete"), 1, item);
}

VALUE rb_ary_delete_at(VALUE array, long index) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_array_delete_at(nat_c_extension_env(), array, index, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_ary_join(VALUE array, VALUE separator) {
    if (!NIL_P(separator))
        StringValue(separator);
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_array_join(nat_c_extension_env(), array, separator, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_ary_subseq(VALUE array, long start, long length) {
    VALUE payload;
    uint32_t status = nat_cext_array_subseq(nat_c_extension_env(), array, start, length, &payload);
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_ary_pop(VALUE array) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_array_pop(nat_c_extension_env(), array, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}
int rb_const_defined(VALUE parent, ID name) { return RTEST(rb_funcall(parent, rb_intern("const_defined?"), 1, name)); }
void rb_const_set(VALUE parent, ID name, VALUE value) { rb_funcall(parent, rb_intern("const_set"), 2, name, value); }
VALUE rb_const_remove(VALUE parent, ID name) { return rb_funcall(parent, rb_intern("remove_const"), 1, name); }
void rb_define_const(VALUE parent, const char *name, VALUE value) { rb_const_set(parent, rb_intern(name), value); }
VALUE rb_path_to_class(VALUE path) { return rb_funcall(rb_cObject, rb_intern("const_get"), 1, path); }
const char *rb_class2name(VALUE klass) {
    VALUE name = rb_class_name(klass);
    return NIL_P(name) ? NULL : StringValueCStr(name);
}

const char *rb_obj_classname(VALUE value) {
    VALUE klass = rb_obj_class(value);
    VALUE name = rb_class_name(klass);
    if (NIL_P(name))
        name = rb_funcall(klass, rb_intern("to_s"), 0);
    return StringValueCStr(name);
}

VALUE rb_class_name(VALUE klass) { return rb_funcall(klass, rb_intern("name"), 0); }
VALUE rb_class_superclass(VALUE klass) { return rb_funcallv(klass, rb_intern("superclass"), 0, NULL); }

extern uint32_t nat_cext_class_new_instance(void *, VALUE, size_t, const VALUE *, bool, VALUE *);
extern uint32_t nat_cext_obj_call_init(void *, VALUE, size_t, const VALUE *, VALUE *);

void rb_obj_call_init(VALUE object, int argc, const VALUE *argv) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_obj_call_init(nat_c_extension_env(), object, argc, argv, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
}

VALUE rb_class_new_instance(int argc, const VALUE *argv, VALUE klass) {
    return rb_class_new_instance_kw(argc, argv, klass, 0);
}

VALUE rb_class_new_instance_kw(int argc, const VALUE *argv, VALUE klass, int keywords) {
    VALUE result;
    bool pass_keywords = argc > 0 && (keywords == RB_PASS_CALLED_KEYWORDS ? current_frame()->keywords : keywords != 0);
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_class_new_instance(nat_c_extension_env(), klass, argc, argv, pass_keywords, &result);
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

VALUE rb_data_typed_object_zalloc(VALUE klass, size_t size, const rb_data_type_t *type) {
    void *data;
    return nat_c_data_make(klass, type, size, &data);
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
    if (RB_TYPE_P(value, type))
        return;
    static const char *const names[] = {
        [T_OBJECT] = "Object",
        [T_CLASS] = "Class",
        [T_MODULE] = "Module",
        [T_FLOAT] = "Float",
        [T_STRING] = "String",
        [T_REGEXP] = "Regexp",
        [T_ARRAY] = "Array",
        [T_HASH] = "Hash",
        [T_STRUCT] = "Struct",
        [T_BIGNUM] = "Integer",
        [T_FILE] = "File",
        [T_DATA] = "Data",
        [T_MATCH] = "MatchData",
        [T_COMPLEX] = "Complex",
        [T_RATIONAL] = "Rational",
        [T_NIL] = "nil",
        [T_TRUE] = "true",
        [T_FALSE] = "false",
        [T_SYMBOL] = "Symbol",
        [T_FIXNUM] = "Integer",
        [T_UNDEF] = "undefined",
    };
    const char *name = (unsigned int)type < sizeof(names) / sizeof(*names) ? names[type] : NULL;
    if (!name)
        rb_bug("unknown Ruby object type %d", type);
    rb_raise(rb_eTypeError, "wrong argument type %" PRIsVALUE " (expected %s)", rb_obj_class(value), name);
}

extern uint32_t nat_cext_optional_conversion(void *, VALUE, const char *, VALUE *);
extern uint32_t nat_cext_io_descriptor(void *, VALUE, VALUE *);

int rb_io_descriptor(VALUE io) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_descriptor(nat_c_extension_env(), io, &result);
    nat_rust_gc_lock();
    return FIX2INT(nat_c_extension_outcome(status, result));
}

static bool conversion_type_matches(VALUE value, int type, const char *name) {
    if (!RB_TYPE_P(value, type))
        return false;
    return type != T_DATA || rb_obj_is_kind_of(value, rb_path2class(name));
}

static VALUE optional_conversion(VALUE value, const char *method) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_optional_conversion(nat_c_extension_env(), value, method, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_convert_type(VALUE value, int type, const char *name, const char *method) {
    if (conversion_type_matches(value, type, name))
        return value;
    VALUE converted = optional_conversion(value, method);
    if (!conversion_type_matches(converted, type, name)) {
        VALUE original_class = rb_obj_class(value);
        if (NIL_P(converted))
            rb_raise(rb_eTypeError, "can't convert %V into %s", original_class, name);
        rb_raise(rb_eTypeError, "can't convert %V to %s (%V#%s gives %V)",
            original_class, name, original_class, method, rb_obj_class(converted));
    }
    return converted;
}

VALUE rb_check_convert_type(VALUE value, int type, const char *name, const char *method) {
    if (conversion_type_matches(value, type, name))
        return value;
    VALUE converted = optional_conversion(value, method);
    if (!NIL_P(converted) && !conversion_type_matches(converted, type, name))
        rb_raise(rb_eTypeError, "can't convert %V to %s (%V#%s gives %V)",
            rb_obj_class(value), name, rb_obj_class(value), method, rb_obj_class(converted));
    return converted;
}

extern uint32_t nat_cext_to_int(void *, VALUE, VALUE *);

VALUE rb_to_int(VALUE value) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_to_int(nat_c_extension_env(), value, &payload);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_to_symbol(VALUE value) {
    return RB_SYMBOL_P(value) ? value : rb_str_intern(StringValue(value));
}

VALUE rb_String(VALUE value) {
    return rb_funcall(rb_mKernel, rb_intern("String"), 1, value);
}

VALUE rb_obj_is_instance_of(VALUE value, VALUE klass) {
    return rb_obj_class(value) == klass ? Qtrue : Qfalse;
}

VALUE rb_Integer(VALUE value) {
    return rb_funcall(rb_mKernel, rb_intern("Integer"), 1, value);
}

VALUE rb_check_hash_type(VALUE value) {
    if (RB_TYPE_P(value, T_HASH) || NIL_P(value))
        return value;
    VALUE hash = optional_conversion(value, "to_hash");
    if (!NIL_P(hash) && !RB_TYPE_P(hash, T_HASH))
        rb_raise(rb_eTypeError, "can't convert %V to Hash (%V#to_hash gives %V)",
            rb_obj_class(value), rb_obj_class(value), rb_obj_class(hash));
    return hash;
}

VALUE rb_check_string_type(VALUE value) {
    if (RB_TYPE_P(value, T_STRING))
        return value;
    VALUE string = optional_conversion(value, "to_str");
    if (!NIL_P(string) && !RB_TYPE_P(string, T_STRING))
        rb_raise(rb_eTypeError, "can't convert %V into String (%V#to_str gives %V)",
            rb_obj_class(value), rb_obj_class(value), rb_obj_class(string));
    return string;
}

VALUE rb_time_new(time_t seconds, long microseconds) {
    return rb_funcall(nat_c_core_class("Time"), rb_intern("at"), 2, LL2NUM(seconds), LONG2NUM(microseconds));
}

VALUE rb_str_to_str(VALUE value) { return StringValue(value); }
VALUE rb_str_equal(VALUE value, VALUE other) { return rb_funcall(value, rb_intern("=="), 1, other); }

VALUE rb_str_drop_bytes(VALUE value, long length) {
    long current = RSTRING_LEN(value);
    if (length <= 0)
        return value;
    if (length > current)
        length = current;
    return rb_funcall(value, rb_intern("replace"), 1, rb_str_subseq(value, length, current - length));
}

VALUE rb_str_inspect(VALUE value) { return rb_inspect(value); }
VALUE rb_str_resurrect(VALUE value) {
    return rb_enc_str_new(RSTRING_PTR(value), RSTRING_LEN(value), rb_enc_get(value));
}

VALUE rb_obj_as_string(VALUE value) {
    if (RB_TYPE_P(value, T_STRING))
        return value;
    VALUE string = rb_funcall(value, rb_intern("to_s"), 0);
    if (RB_TYPE_P(string, T_STRING))
        return string;
    VALUE method = rb_funcall(rb_mKernel, rb_intern("instance_method"), 1, ID2SYM(rb_intern("to_s")));
    return rb_funcall(method, rb_intern("bind_call"), 1, value);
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

static uint64_t unsigned_integer(VALUE value, unsigned int width) {
    VALUE result;
    uint64_t integer;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_unsigned_integer(nat_c_extension_env(), value, width, &integer, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
    return integer;
}

unsigned long long rb_num2ull(VALUE value) { return unsigned_integer(value, sizeof(unsigned long long) * CHAR_BIT); }
unsigned long rb_num2ulong(VALUE value) { return unsigned_integer(value, sizeof(unsigned long) * CHAR_BIT); }
unsigned int rb_num2uint(VALUE value) { return unsigned_integer(value, sizeof(unsigned int) * CHAR_BIT); }
unsigned short rb_num2ushort(VALUE value) { return unsigned_integer(value, sizeof(unsigned short) * CHAR_BIT); }

int rb_long2int(long value) {
    if (value < INT_MIN || value > INT_MAX)
        rb_raise(rb_eRangeError, "integer %ld too big to convert to `int'", value);
    return (int)value;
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
    return rb_str_to_inum(rb_str_new2(text), base, strict);
}

VALUE rb_str_to_inum(VALUE string, int base, int strict) {
    if (strict)
        return rb_funcall(rb_mKernel, rb_intern("Integer"), 2, string, LONG2FIX(base));
    return rb_funcall(string, rb_intern("to_i"), 1, LONG2FIX(base));
}

VALUE rb_int_positive_pow(long base, unsigned long exponent) {
    return rb_funcall(LONG2NUM(base), rb_intern("**"), 1, ULONG2NUM(exponent));
}

unsigned long ruby_scan_digits(const char *text, ssize_t length, int base, size_t *consumed, int *overflow) {
    unsigned long result = 0;
    *consumed = 0;
    *overflow = 0;
    while (length < 0 || *consumed < (size_t)length) {
        unsigned char c = text[*consumed];
        int digit = c >= '0' && c <= '9' ? c - '0' : (c | 32) - 'a' + 10;
        if (!(c >= '0' && c <= '9') && ((c | 32) < 'a' || (c | 32) > 'z'))
            break;
        if (digit >= base)
            break;
        unsigned long product;
        *overflow |= __builtin_mul_overflow(result, (unsigned long)base, &product);
        *overflow |= __builtin_add_overflow(product, (unsigned long)digit, &result);
        ++*consumed;
    }
    return result;
}

VALUE rb_ary_new_from_values(long length, const VALUE *values) {
    VALUE result;
    uint32_t status = nat_cext_array(length, values, &result);
    return nat_c_extension_outcome(status, result);
}

extern uint32_t nat_cext_array_with_capacity(size_t, VALUE *);
extern void nat_cext_array_push(VALUE, VALUE);

VALUE rb_ary_new2(long capacity) {
    if (capacity < 0)
        rb_raise(rb_eArgError, "negative array size");
    VALUE result;
    uint32_t status = nat_cext_array_with_capacity(capacity, &result);
    return nat_c_extension_outcome(status, result);
}

void rb_ary_store(VALUE array, long index, VALUE value) {
    rb_funcall(array, rb_intern("[]="), 2, LONG2NUM(index), value);
}

VALUE rb_ary_push(VALUE array, VALUE value) {
    rb_check_frozen(array);
    nat_cext_array_push(array, value);
    return array;
}

VALUE rb_hash_new(void) {
    VALUE result;
    uint32_t status = nat_cext_hash(&result);
    return nat_c_extension_outcome(status, result);
}

void rb_hash_set_ifnone(VALUE hash, VALUE value) {
    rb_funcall(hash, rb_intern("default="), 1, value);
}

VALUE rb_hash_aref(VALUE hash, VALUE key) { return rb_funcall(hash, rb_intern("[]"), 1, key); }
VALUE rb_hash_clear(VALUE hash) { return rb_funcall(hash, rb_intern("clear"), 0); }
VALUE rb_hash_dup(VALUE hash) { return rb_obj_dup(hash); }
extern uint32_t nat_cext_hash_lookup(void *, VALUE, VALUE, VALUE, VALUE *);
VALUE rb_hash_lookup2(VALUE hash, VALUE key, VALUE fallback) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_hash_lookup(nat_c_extension_env(), hash, key, fallback, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}
VALUE rb_hash_delete(VALUE hash, VALUE key) { return rb_funcall(hash, rb_intern("delete"), 1, key); }
VALUE rb_hash(VALUE value) { return rb_funcall(value, rb_intern("hash"), 0); }

st_index_t rb_memhash(const void *bytes, long length) {
    VALUE string = rb_str_new(bytes, length);
    return (st_index_t)NUM2LONG(rb_hash(string));
}

VALUE rb_ary_new3(long length, ...) {
    VALUE array = rb_ary_new2(length);
    va_list args;
    va_start(args, length);
    for (long i = 0; i < length; ++i)
        rb_ary_push(array, va_arg(args, VALUE));
    va_end(args);
    return array;
}

double rb_num2dbl(VALUE value) {
    if (RB_TYPE_P(value, T_FLOAT))
        return RFLOAT_VALUE(value);
    if (!rb_obj_is_kind_of(value, rb_cNumeric))
        rb_raise(rb_eTypeError, "no implicit conversion to float");
    return RFLOAT_VALUE(rb_convert_type(value, T_FLOAT, "Float", "to_f"));
}

extern bool nat_cext_range_endpoints(VALUE, VALUE *, VALUE *, bool *);

VALUE rb_range_beg_len(VALUE range, long *begin, long *length, long size, int error) {
    VALUE first, last;
    bool exclusive;
    if (!nat_cext_range_endpoints(range, &first, &last, &exclusive)) {
        if (rb_obj_is_kind_of(range, nat_c_core_class("Enumerator::ArithmeticSequence")))
            return Qfalse;
        first = rb_check_funcall(range, rb_intern("begin"), 0, NULL);
        if (first == Qundef)
            return Qfalse;
        last = rb_check_funcall(range, rb_intern("end"), 0, NULL);
        if (last == Qundef)
            return Qfalse;
        VALUE excludes_end = rb_check_funcall(range, rb_intern("exclude_end?"), 0, NULL);
        if (excludes_end == Qundef)
            return Qfalse;
        exclusive = RTEST(excludes_end);
    }
    long start = NIL_P(first) ? 0 : NUM2LONG(first);
    long end = NIL_P(last) ? -1 : NUM2LONG(last);
    if (start < 0)
        start += size;
    if (start < 0 || (error != 1 && start > size)) {
        if (error)
            rb_raise(rb_eRangeError, "%+V out of range", range);
        return Qnil;
    }
    if (end < 0)
        end += size;
    if ((!exclusive || NIL_P(last)) && end < LONG_MAX)
        end++;
    if (error != 1 && end > size)
        end = size;
    *begin = start;
    *length = end > start ? end - start : 0;
    return Qtrue;
}

int rb_cmpint(VALUE result, VALUE left, VALUE right) {
    if (NIL_P(result))
        rb_raise(rb_eArgError, "comparison of %V with %V failed", rb_obj_class(left), rb_obj_class(right));
    if (FIXNUM_P(result)) {
        long n = FIX2LONG(result);
        return (n > 0) - (n < 0);
    }
    if (RTEST(rb_funcall(result, rb_intern(">"), 1, INT2FIX(0))))
        return 1;
    return RTEST(rb_funcall(result, rb_intern("<"), 1, INT2FIX(0))) ? -1 : 0;
}

static VALUE numeric_coerce(VALUE left, VALUE right, bool required) {
    VALUE pair = rb_check_funcall(right, rb_intern("coerce"), 1, &left);
    if (pair == Qundef) {
        if (required) {
            VALUE description = RB_SPECIAL_CONST_P(right) || RB_SYMBOL_P(right) || RB_FLOAT_TYPE_P(right)
                ? rb_inspect(right)
                : rb_obj_class(right);
            rb_raise(rb_eTypeError, "%V can't be coerced into %V", description, rb_obj_class(left));
        }
        return Qnil;
    }
    if (!required && NIL_P(pair))
        return Qnil;
    if (!RB_TYPE_P(pair, T_ARRAY) || RARRAY_LEN(pair) != 2)
        rb_raise(rb_eTypeError, "coerce must return [x, y]");
    return pair;
}

VALUE rb_num_coerce_cmp(VALUE left, VALUE right, ID operation) {
    VALUE pair = numeric_coerce(left, right, false);
    if (NIL_P(pair))
        return Qnil;
    return rb_funcall(RARRAY_AREF(pair, 0), operation, 1, RARRAY_AREF(pair, 1));
}

VALUE rb_num_coerce_bin(VALUE left, VALUE right, ID operation) {
    VALUE pair = numeric_coerce(left, right, true);
    return rb_funcall(RARRAY_AREF(pair, 0), operation, 1, RARRAY_AREF(pair, 1));
}

VALUE rb_num_coerce_relop(VALUE left, VALUE right, ID operation) {
    VALUE result = rb_num_coerce_cmp(left, right, operation);
    if (NIL_P(result))
        rb_cmpint(result, left, right);
    return result;
}

VALUE rb_Rational(VALUE numerator, VALUE denominator) {
    return rb_rational_new2(numerator, denominator);
}

VALUE rb_rational_new2(VALUE numerator, VALUE denominator) {
    return rb_funcall(rb_mKernel, rb_intern("Rational"), 2, numerator, denominator);
}

VALUE rb_rational_new1(VALUE numerator) { return rb_rational_new2(numerator, INT2FIX(1)); }
VALUE rb_rational_new(VALUE numerator, VALUE denominator) { return rb_rational_new2(numerator, denominator); }
VALUE rb_rational_num(VALUE rational) { return rb_funcall(rational, rb_intern("numerator"), 0); }
VALUE rb_rational_den(VALUE rational) { return rb_funcall(rational, rb_intern("denominator"), 0); }

VALUE rb_marshal_load(VALUE string) {
    return rb_funcall(nat_c_core_class("Marshal"), rb_intern("load"), 1, string);
}

extern uint32_t nat_cext_current_method(void *, VALUE *);
extern int nat_cext_block_given(void *);

int rb_block_given_p(void) { return nat_cext_block_given(nat_c_extension_env()); }

void rb_need_block(void) {
    if (!rb_block_given_p())
        rb_raise(nat_c_core_class("LocalJumpError"), "no block given");
}

VALUE rb_thread_local_aref(VALUE thread, ID key) { return rb_funcall(thread, rb_intern("[]"), 1, ID2SYM(key)); }
VALUE rb_thread_local_aset(VALUE thread, ID key, VALUE value) { return rb_funcall(thread, rb_intern("[]="), 2, ID2SYM(key), value); }

VALUE nat_c_enumerator(VALUE receiver, int argc, const VALUE *argv) {
    VALUE args[argc + 1];
    VALUE name;
    uint32_t status = nat_cext_current_method(nat_c_extension_env(), &name);
    args[0] = nat_c_extension_outcome(status, name);
    for (int i = 0; i < argc; ++i)
        args[i + 1] = argv[i];
    return rb_funcallv_kw(receiver, rb_intern("enum_for"), argc + 1, args, RB_PASS_CALLED_KEYWORDS);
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
        rb_raise(rb_eArgError, "negative string size (or size too big)");
    VALUE result;
    uint32_t status = nat_cext_string(bytes, length, encoding, &result);
    return nat_c_extension_outcome(status, result);
}
VALUE rb_str_new(const char *bytes, long length) { return new_string(bytes, length, rb_ascii8bit_encindex()); }
VALUE rb_str_new2(const char *text) { return rb_str_new(text, strlen(text)); }
VALUE rb_utf8_str_new(const char *bytes, long length) { return new_string(bytes, length, rb_utf8_encindex()); }
VALUE rb_utf8_str_new_cstr(const char *bytes) { return rb_utf8_str_new(bytes, strlen(bytes)); }
VALUE rb_utf8_str_new_static(const char *bytes, long length) { return rb_utf8_str_new(bytes, length); }
VALUE rb_usascii_str_new(const char *bytes, long length) { return new_string(bytes, length, rb_usascii_encindex()); }
VALUE rb_enc_str_new(const char *bytes, long length, rb_encoding *encoding) {
    return new_string(bytes, length, nat_cext_encoding_index(encoding));
}

extern uint32_t nat_cext_interned_string(const char *, size_t, rb_encoding *, VALUE *);

VALUE rb_enc_interned_str(const char *bytes, long length, rb_encoding *encoding) {
    if (length < 0)
        rb_raise(rb_eArgError, "negative string size");
    VALUE result;
    uint32_t status = nat_cext_interned_string(bytes, length, encoding ? encoding : rb_ascii8bit_encoding(), &result);
    return nat_c_extension_outcome(status, result);
}

VALUE rb_enc_interned_str_cstr(const char *text, rb_encoding *encoding) {
    return rb_enc_interned_str(text, strlen(text), encoding);
}

ID rb_intern3(const char *bytes, long length, rb_encoding *encoding) {
    return SYM2ID(rb_str_intern(rb_enc_str_new(bytes, length, encoding)));
}

rb_encoding *rb_locale_encoding(void) { return rb_find_encoding(rb_str_new_cstr("locale")); }
rb_encoding *rb_filesystem_encoding(void) { return rb_find_encoding(rb_str_new_cstr("filesystem")); }

VALUE rb_external_str_new_with_enc(const char *bytes, long length, rb_encoding *encoding) {
    VALUE string = rb_enc_str_new(bytes, length, encoding);
    rb_encoding *internal = rb_default_internal_encoding();
    return internal ? rb_str_conv_enc(string, encoding, internal) : string;
}

VALUE rb_locale_str_new_cstr(const char *string) {
    return rb_external_str_new_with_enc(string, strlen(string), rb_locale_encoding());
}

VALUE rb_filesystem_str_new(const char *bytes, long length) {
    return rb_external_str_new_with_enc(bytes, length, rb_filesystem_encoding());
}

VALUE rb_filesystem_str_new_cstr(const char *string) {
    return rb_filesystem_str_new(string, strlen(string));
}

VALUE rb_enc_from_encoding(rb_encoding *encoding) { return encoding ? (VALUE)(uintptr_t)encoding : Qnil; }
VALUE rb_enc_str_new_cstr(const char *bytes, rb_encoding *encoding) { return rb_enc_str_new(bytes, strlen(bytes), encoding); }
VALUE rb_enc_associate(VALUE value, rb_encoding *encoding) { return rb_enc_associate_index(value, nat_cext_encoding_index(encoding)); }
rb_encoding *rb_default_external_encoding(void) {
    VALUE encoding = rb_funcall(nat_c_core_class("Encoding"), rb_intern("default_external"), 0);
    return (rb_encoding *)(uintptr_t)encoding;
}

rb_encoding *rb_find_encoding(VALUE value) {
    VALUE klass = nat_c_core_class("Encoding");
    if (!rb_obj_is_kind_of(value, klass)) {
        value = StringValue(value);
        if (memchr(RSTRING_PTR(value), ':', RSTRING_LEN(value)))
            return NULL;
        value = rb_funcall(klass, rb_intern("find"), 1, value);
    }
    return (rb_encoding *)(uintptr_t)value;
}

int rb_enc_find_index(const char *name) { return nat_cext_encoding_index(rb_find_encoding(rb_str_new2(name))); }

rb_encoding *rb_to_encoding(VALUE value) {
    rb_encoding *encoding = rb_find_encoding(value);
    if (!encoding)
        rb_raise(rb_eArgError, "unknown encoding name - %V", value);
    return encoding;
}

VALUE rb_str_split(VALUE value, const char *separator) {
    return rb_funcall(value, rb_intern("split"), 1, rb_str_new_cstr(separator));
}
static VALUE convert_string_encoding(VALUE data) {
    const VALUE *args = (const VALUE *)(uintptr_t)data;
    return rb_funcallv(args[0], rb_intern("encode"), 2, args + 1);
}

VALUE rb_str_conv_enc(VALUE string, rb_encoding *source, rb_encoding *destination) {
    if (!source)
        source = rb_enc_get(string);
    if (!destination || source == destination)
        return string;
    if (destination == rb_ascii8bit_encoding() || (rb_enc_asciicompat(destination) && rb_enc_str_coderange(string) == ENC_CODERANGE_7BIT))
        return rb_enc_associate(rb_str_dup(string), destination);
    VALUE operands[] = { string, rb_enc_from_encoding(destination), rb_enc_from_encoding(source) };
    VALUE previous = rb_errinfo();
    int state;
    VALUE converted = rb_protect(convert_string_encoding, (VALUE)(uintptr_t)operands, &state);
    if (state) {
        if (!rb_obj_is_kind_of(rb_errinfo(), nat_c_core_class("EncodingError")))
            rb_jump_tag(state);
        rb_set_errinfo(previous);
        return string;
    }
    return converted;
}

VALUE rb_str_buf_cat_ascii(VALUE string, const char *bytes) {
    long length = strlen(bytes);
    rb_encoding *encoding = rb_enc_get(string);
    if (rb_enc_asciicompat(encoding))
        return rb_str_cat(string, bytes, length);
    VALUE ascii = rb_usascii_str_new(bytes, length);
    return rb_str_append(string, rb_str_conv_enc(ascii, rb_usascii_encoding(), encoding));
}

VALUE rb_enc_uint_chr(unsigned int codepoint, rb_encoding *encoding) {
    return rb_funcall(UINT2NUM(codepoint), rb_intern("chr"), 1, rb_enc_from_encoding(encoding));
}

int rb_enc_codelen(unsigned int codepoint, rb_encoding *encoding) {
    char buffer[16];
    return rb_enc_mbcput(codepoint, buffer, encoding);
}

const char *rb_enc_right_char_head(const char *start, const char *pointer, const char *end, rb_encoding *encoding) {
    while (start < pointer && start < end)
        start += rb_enc_mbclen(start, end, encoding);
    return start;
}

VALUE rb_reg_new(const char *pattern, long length, int options) {
    VALUE args[] = { rb_str_new(pattern, length), INT2FIX(options) };
    return rb_class_new_instance(2, args, nat_c_core_class("Regexp"));
}

VALUE rb_reg_nth_match(int index, VALUE match) {
    return NIL_P(match) ? Qnil : rb_funcall(match, rb_intern("[]"), 1, INT2NUM(index));
}

VALUE rb_str_subseq(VALUE value, long start, long length) {
    return rb_funcall(value, rb_intern("byteslice"), 2, LONG2NUM(start), LONG2NUM(length));
}

VALUE rb_str_format(int argc, const VALUE *argv, VALUE format) {
    return rb_funcall(format, rb_intern("%"), 1, rb_ary_new_from_values(argc, argv));
}

char *rb_string_value_cstr(volatile VALUE *value) {
    VALUE string = rb_string_value(value);
    char *text = RSTRING_PTR(string);
    if (memchr(text, '\0', RSTRING_LEN(string)))
        rb_raise(rb_eArgError, "string contains null byte");
    return text;
}
extern uint32_t nat_cext_string_reserve(VALUE, size_t, VALUE *);

VALUE rb_str_buf_new(long capacity) {
    if (capacity < 0)
        rb_raise(rb_eArgError, "negative string capacity");
    VALUE string = rb_str_new(NULL, 0);
    VALUE payload;
    uint32_t status = nat_cext_string_reserve(string, (size_t)capacity, &payload);
    nat_c_extension_outcome(status, payload);
    return string;
}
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
extern uint32_t nat_cext_string_value(void *, VALUE, VALUE *);
VALUE rb_string_value(volatile VALUE *value) {
    if (RB_TYPE_P(*value, T_STRING))
        return *value;
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_string_value(nat_c_extension_env(), *value, &result);
    nat_rust_gc_lock();
    return *value = nat_c_extension_outcome(status, result);
}
extern uint32_t nat_cext_string_append(void *, VALUE, VALUE, VALUE *);
VALUE rb_str_append(VALUE string, VALUE suffix) {
    StringValue(suffix);
    rb_str_modify(string);
    VALUE result;
    uint32_t status = nat_cext_string_append(nat_c_extension_env(), string, suffix, &result);
    return nat_c_extension_outcome(status, result);
}
VALUE rb_str_plus(VALUE string, VALUE suffix) {
    return rb_funcall(string, rb_intern("+"), 1, suffix);
}

VALUE rb_str_concat(VALUE string, VALUE suffix) { return rb_str_append(string, suffix); }
VALUE rb_str_substr(VALUE value, long start, long length) {
    return rb_funcall(value, rb_intern("[]"), 2, LONG2NUM(start), LONG2NUM(length));
}

extern uint32_t nat_cext_string_cat(VALUE, const char *, size_t, VALUE *);
extern uint32_t nat_cext_string_dump(void *, VALUE, VALUE *);
extern bool nat_cext_string_temporarily_locked(VALUE);

static bool string_can_modify_directly(VALUE string) {
    return !rb_obj_frozen_p(string) && !nat_c_string_chilled(string) && !nat_cext_string_temporarily_locked(string);
}

static VALUE append_bytes(VALUE string, const char *bytes, long length) {
    VALUE result;
    uint32_t status = nat_cext_string_cat(string, bytes, length, &result);
    return nat_c_extension_outcome(status, result);
}

VALUE rb_str_cat(VALUE string, const char *bytes, long length) {
    if (length < 0)
        rb_raise(rb_eArgError, "negative string length");
    rb_check_frozen(string);
    return append_bytes(string, bytes, length);
}

VALUE rb_enc_str_buf_cat(VALUE string, const char *bytes, long length, rb_encoding *encoding) {
    // With matching encodings we can append directly. Otherwise keep the
    // source in a Ruby String for encoding negotiation or Ruby callbacks.
    if (bytes && length > 0 && rb_enc_get(string) == encoding && string_can_modify_directly(string))
        return append_bytes(string, bytes, length);
    return rb_str_append(string, rb_enc_str_new(bytes, length, encoding));
}

VALUE rb_str_cat2(VALUE string, const char *text) { return rb_str_cat(string, text, strlen(text)); }

VALUE rb_str_dump(VALUE value) {
    VALUE result;
    uint32_t status = nat_cext_string_dump(nat_c_extension_env(), value, &result);
    return nat_c_extension_outcome(status, result);
}
extern uint32_t nat_cext_string_modify(void *, VALUE, VALUE *);
extern bool nat_cext_string_swap_temporary_lock(VALUE, bool);

VALUE rb_str_locktmp(VALUE value) {
    if (nat_cext_string_swap_temporary_lock(value, true))
        rb_raise(rb_eRuntimeError, "temporal locking already locked string");
    return value;
}

VALUE rb_str_unlocktmp(VALUE value) {
    if (!nat_cext_string_swap_temporary_lock(value, false))
        rb_raise(rb_eRuntimeError, "temporal unlocking already unlocked string");
    return value;
}

void rb_str_modify(VALUE value) {
    if (string_can_modify_directly(value))
        return;
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_string_modify(nat_c_extension_env(), value, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

void rb_str_modify_expand(VALUE value, long extra) {
    rb_str_modify(value);
    if (extra < 0)
        rb_raise(rb_eArgError, "negative string expansion");
    VALUE result;
    uint32_t status = nat_cext_string_reserve(value, (size_t)RSTRING_LEN(value) + (size_t)extra, &result);
    nat_c_extension_outcome(status, result);
}

extern uint32_t nat_cext_string_resize(VALUE, size_t, VALUE *);
extern bool nat_cext_string_set_initialized_length(VALUE, size_t);
extern uint32_t nat_cext_string_replace(void *, VALUE, VALUE, VALUE *);

VALUE rb_str_replace(VALUE value, VALUE replacement) {
    rb_str_modify(value);
    if (value == replacement)
        return value;
    StringValue(replacement);
    VALUE payload;
    uint32_t status = nat_cext_string_replace(nat_c_extension_env(), value, replacement, &payload);
    return nat_c_extension_outcome(status, payload);
}

VALUE rb_str_resize(VALUE value, long length) {
    if (length < 0)
        rb_raise(rb_eArgError, "negative string size");
    rb_str_modify(value);
    VALUE result;
    uint32_t status = nat_cext_string_resize(value, length, &result);
    nat_c_extension_outcome(status, result);
    return value;
}

void rb_str_set_len(VALUE value, long length) {
    if (length < 0)
        rb_raise(rb_eArgError, "negative string size");
    rb_str_modify(value);
    if (!nat_cext_string_set_initialized_length(value, (size_t)length))
        rb_raise(rb_eRuntimeError, "string length exceeds capacity");
}

VALUE rb_inspect(VALUE value) { return rb_funcall(value, rb_intern("inspect"), 0); }

extern uint32_t nat_cext_call_proc(void *, VALUE, size_t, const VALUE *, VALUE *);
extern uint32_t nat_llvm_yield_checked(void *, uint64_t, const VALUE *, int, VALUE *);

VALUE rb_yield(VALUE argument) { return rb_yield_values2(1, &argument); }

VALUE rb_yield_values2(int argc, const VALUE *argv) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_llvm_yield_checked(nat_c_extension_env(), argc, argv, 0, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_proc_call_with_block(VALUE value, int argc, const VALUE *argv, VALUE block) {
    if (!NIL_P(block))
        abort();
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_call_proc(nat_c_extension_env(), value, argc, argv, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}
VALUE rb_io_close(VALUE io) { return rb_funcallv(io, rb_intern("close"), 0, NULL); }

VALUE rb_file_open_str(VALUE path, const char *mode) {
    return rb_funcall(nat_c_core_class("File"), rb_intern("open"), 2, path, rb_str_new_cstr(mode));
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
    return rescue ? rescue(data, error) : Qnil;
}

VALUE rb_rescue2(NatCProtected body, VALUE argument, VALUE (*rescue)(VALUE, VALUE), VALUE data, ...) {
    int state;
    VALUE value = rb_protect(body, argument, &state);
    if (!state)
        return value;
    VALUE error = rb_errinfo();
    if (state != 1)
        nat_c_extension_jump(state, error);

    va_list classes;
    va_start(classes, data);
    VALUE klass;
    bool matched = false;
    while ((klass = va_arg(classes, VALUE)) != 0) {
        if (rb_obj_is_kind_of(error, klass)) {
            matched = true;
            break;
        }
    }
    va_end(classes);
    if (!matched)
        nat_c_extension_jump(state, error);
    rb_set_errinfo(Qnil);
    return rescue ? rescue(data, error) : Qnil;
}

extern uint32_t nat_cext_exc_set_message(void *, VALUE, VALUE, VALUE *);
void rb_exc_set_message(VALUE exception, VALUE message) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_exc_set_message(nat_c_extension_env(), exception, message, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

VALUE rb_exc_new_cstr(VALUE klass, const char *message) {
    return rb_exc_new_str(klass, rb_str_new_cstr(message));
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
            rb_str_cat2(result, format);
            break;
        }
        rb_str_cat(result, format, percent - format);
        format = percent + 1;
        bool sign = *format == '+';
        if (sign)
            ++format;
        VALUE part;
        char number[384];
        if (*format == 'V') {
            VALUE value = va_arg(args, VALUE);
            part = rb_funcall(value, rb_intern(sign ? "inspect" : "to_s"), 0);
        } else if (*format == 's') {
            const char *text = va_arg(args, const char *);
            if (!text)
                text = "(null)";
            part = rb_utf8_str_new(text, strlen(text));
        } else if (*format == '.' && format[1] == '*' && format[2] == 's') {
            int limit = va_arg(args, int);
            const char *text = va_arg(args, const char *);
            part = rb_utf8_str_new(text, limit < 0 ? strlen(text) : strnlen(text, limit));
            format += 2;
        } else if (*format == 'z' && format[1] == 'u') {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%zu", va_arg(args, size_t));
            part = rb_utf8_str_new(number, length);
            format++;
        } else if (*format == 'z' && format[1] == 'd') {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%zd", va_arg(args, ssize_t));
            part = rb_utf8_str_new(number, length);
            format++;
        } else if (*format == 'l' && format[1] == 'd') {
            // A signed 64-bit decimal, with its sign and NUL, fits in number.
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%ld", va_arg(args, long));
            part = rb_utf8_str_new(number, length);
            format++;
        } else if (strncmp(format, "08lX", 4) == 0) {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%08lX", va_arg(args, unsigned long));
            part = rb_utf8_str_new(number, length);
            format += 3;
        } else if (*format == 'p') {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%p", va_arg(args, void *));
            part = rb_utf8_str_new(number, length);
        } else if (format[0] == '0' && format[1] == '2' && format[2] == 'd') {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%02d", va_arg(args, int));
            part = rb_utf8_str_new(number, length);
            format += 2;
        } else if (format[0] == '.' && format[1] == '0' && format[2] == 'f') {
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = snprintf(number, sizeof(number), "%.0f", va_arg(args, double));
            part = rb_utf8_str_new(number, length);
            format += 2;
        } else if (*format == 'd') {
            // The buffer also fits the widest supported int.
            int value = va_arg(args, int);
            // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
            int length = sign ? snprintf(number, sizeof(number), "%+d", value) : snprintf(number, sizeof(number), "%d", value);
            part = rb_utf8_str_new(number, length);
        } else if (*format == 'c') {
            char character = (char)va_arg(args, int);
            part = rb_utf8_str_new(&character, 1);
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
    return encoding ? rb_enc_associate(result, encoding) : result;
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

extern uint32_t nat_cext_fatal(VALUE, VALUE *);

_Noreturn void rb_fatal(const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    VALUE exception = rb_exc_new_str(rb_eException, message);
    VALUE result;
    uint32_t status = nat_cext_fatal(exception, &result);
    nat_c_extension_jump(status, result);
}

_Noreturn void rb_enc_raise(rb_encoding *encoding, VALUE klass, const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    if (encoding)
        rb_enc_associate_index(message, nat_cext_encoding_index(encoding));
    rb_exc_raise(rb_exc_new_str(klass, message));
}

extern uint32_t nat_cext_warn(void *, VALUE, VALUE *);

void rb_warn(const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_warn(nat_c_extension_env(), message, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

extern uint32_t nat_cext_warning(void *, VALUE, VALUE *);

void rb_warning(const char *format, ...) {
    va_list args;
    va_start(args, format);
    VALUE message = rb_vsprintf(format, args);
    va_end(args);
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_warning(nat_c_extension_env(), message, &result);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, result);
}

_Noreturn void rb_memerror(void) {
    rb_raise(nat_c_core_class("NoMemoryError"), "failed to allocate memory");
}

int rb_check_arity(int argc, int min, int max) {
    if (argc < min || (max >= 0 && argc > max))
        rb_error_arity(argc, min, max);
    return argc;
}

_Noreturn void rb_error_arity(int argc, int min, int max) {
    if (max < 0)
        rb_raise(rb_eArgError, "wrong number of arguments (given %d, expected %d+)", argc, min);
    if (max > min)
        rb_raise(rb_eArgError, "wrong number of arguments (given %d, expected %d..%d)", argc, min, max);
    rb_raise(rb_eArgError, "wrong number of arguments (given %d, expected %d)", argc, min);
}

extern uint32_t nat_cext_global(void *, VALUE, bool, VALUE, VALUE *);
static VALUE access_global(const char *name, bool write, VALUE value) {
    VALUE symbol = ID2SYM(rb_intern(name));
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_global(nat_c_extension_env(), symbol, write, value, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_gv_get(const char *name) {
    if (name[0] == '$')
        return access_global(name, false, Qnil);
    VALUE full_name = rb_sprintf("$%s", name);
    return access_global(StringValueCStr(full_name), false, Qnil);
}

VALUE nat_c_record_separator(void) { return access_global("$/", false, Qnil); }
void rb_lastline_set(VALUE line) { access_global("$_", true, line); }

extern uint32_t nat_cext_io_mode(void *, VALUE, VALUE, int *, int *, rb_io_enc_t *, VALUE *);
int rb_io_extract_encoding_option(VALUE options, rb_encoding **encoding, rb_encoding **external, int *mode) {
    static const char *const names[] = { "encoding", "external_encoding", "internal_encoding" };
    VALUE selected = rb_hash_new();
    bool configured = false;
    for (size_t index = 0; index < sizeof(names) / sizeof(names[0]); ++index) {
        VALUE key = ID2SYM(rb_intern(names[index]));
        VALUE value = rb_hash_lookup2(options, key, Qundef);
        if (value != Qundef) {
            rb_hash_aset(selected, key, value);
            configured = true;
        }
    }
    if (!configured)
        return 0;
    VALUE access_mode = Qnil;
    int flags, file_mode;
    rb_io_enc_t encodings;
    rb_io_extract_modeenc(&access_mode, NULL, selected, &flags, &file_mode, &encodings);
    *encoding = encodings.enc ? encodings.enc : rb_default_external_encoding();
    *external = encodings.enc != encodings.enc2 ? encodings.enc2 : NULL;
    if (mode)
        *mode |= file_mode & FMODE_SETENC_BY_BOM;
    return 1;
}

void rb_io_extract_modeenc(VALUE *mode, const VALUE *permission, VALUE options, int *oflags, int *fmode, rb_io_enc_t *encoding) {
    if (permission)
        rb_raise(rb_eArgError, "permission extraction is unsupported");
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_mode(nat_c_extension_env(), *mode, options, oflags, fmode, encoding, &result);
    nat_rust_gc_lock();
    if (RTEST(nat_c_extension_outcome(status, result)) && NIL_P(*mode))
        *mode = INT2NUM(*oflags);
}

extern uint32_t nat_cext_io_print(void *, VALUE, size_t, const VALUE *, bool, VALUE *);
static VALUE print_to_io(int argc, const VALUE *argv, VALUE io, bool puts) {
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_print(nat_c_extension_env(), io, argc, argv, puts, &result);
    nat_rust_gc_lock();
    return nat_c_extension_outcome(status, result);
}

VALUE rb_io_puts(int argc, const VALUE *argv, VALUE io) { return print_to_io(argc, argv, io, true); }
VALUE rb_io_print(int argc, const VALUE *argv, VALUE io) { return print_to_io(argc, argv, io, false); }

VALUE rb_io_printf(int argc, const VALUE *argv, VALUE io) {
    if (argc) {
        VALUE string = rb_str_format(argc - 1, argv + 1, argv[0]);
        rb_io_write(io, string);
    }
    return Qnil;
}

VALUE rb_io_addstr(VALUE io, VALUE value) {
    rb_io_write(io, value);
    return io;
}

extern uint32_t nat_cext_hash_copy(void *, VALUE, VALUE *);

static int scan_args(int keyword_mode, int argc, const VALUE *argv, const char *format, va_list args) {
    const char *cursor = format;
    int leading = rb_isdigit(*cursor) ? *cursor++ - '0' : 0;
    int optional = rb_isdigit(*cursor) ? *cursor++ - '0' : 0;
    bool scan_rest = *cursor == '*';
    if (scan_rest)
        ++cursor;
    int trailing = rb_isdigit(*cursor) ? *cursor++ - '0' : 0;
    bool scan_keywords = *cursor == ':';
    if (scan_keywords)
        ++cursor;
    bool scan_block = *cursor == '&';
    if (scan_block)
        ++cursor;
    if (*cursor)
        rb_raise(rb_eArgError, "unsupported rb_scan_args format: %s", format);
    VALUE keywords = Qnil;
    if (scan_keywords && argc && (keyword_mode == RB_SCAN_ARGS_KEYWORDS || (keyword_mode == RB_SCAN_ARGS_PASS_CALLED_KEYWORDS && current_frame()->keywords) || (keyword_mode == RB_SCAN_ARGS_LAST_HASH_KEYWORDS && RB_TYPE_P(argv[argc - 1], T_HASH)))) {
        VALUE hash = argv[--argc];
        Check_Type(hash, T_HASH);
        nat_rust_gc_unlock();
        uint32_t status = nat_cext_hash_copy(nat_c_extension_env(), hash, &keywords);
        nat_rust_gc_lock();
        keywords = nat_c_extension_outcome(status, keywords);
    }
    int required = leading + trailing;
    rb_check_arity(argc, required, scan_rest ? -1 : required + optional);
    int index = 0;
    for (int slot = 0; slot < leading + optional; ++slot) {
        VALUE *destination = va_arg(args, VALUE *);
        VALUE value = index < argc - trailing ? argv[index++] : Qnil;
        if (destination)
            *destination = value;
    }
    if (scan_rest) {
        VALUE *destination = va_arg(args, VALUE *);
        int count = argc - trailing - index;
        if (destination)
            *destination = count ? rb_ary_new_from_values(count, argv + index) : rb_ary_new();
        index += count;
    }
    while (index < argc) {
        VALUE *destination = va_arg(args, VALUE *);
        if (destination)
            *destination = argv[index];
        ++index;
    }
    if (scan_keywords) {
        VALUE *destination = va_arg(args, VALUE *);
        if (destination)
            *destination = keywords;
    }
    if (scan_block) {
        VALUE *destination = va_arg(args, VALUE *);
        if (destination)
            *destination = rb_block_given_p() ? rb_block_proc() : Qnil;
    }
    return argc;
}

int rb_scan_args(int argc, const VALUE *argv, const char *format, ...) {
    va_list args;
    va_start(args, format);
    int count = scan_args(RB_SCAN_ARGS_PASS_CALLED_KEYWORDS, argc, argv, format, args);
    va_end(args);
    return count;
}

int rb_scan_args_kw(int keyword_mode, int argc, const VALUE *argv, const char *format, ...) {
    va_list args;
    va_start(args, format);
    int count = scan_args(keyword_mode, argc, argv, format, args);
    va_end(args);
    return count;
}

extern uint32_t nat_cext_get_kwargs(void *, VALUE, const ID *, size_t, size_t, bool, VALUE *, VALUE *);

int rb_get_kwargs(VALUE hash, const ID *names, int required, int optional, VALUE *values) {
    bool rest = optional < 0;
    if (rest)
        optional = -1 - optional;
    VALUE result;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_get_kwargs(nat_c_extension_env(), hash, names, required, optional, rest, values, &result);
    nat_rust_gc_lock();
    return (int)nat_c_extension_outcome(status, result);
}

void ruby_xfree(void *pointer) { free(pointer); }

size_t nat_cext_allocation_size(size_t count, size_t size) {
    if (size && count > SIZE_MAX / size)
        rb_raise(nat_c_core_class("NoMemoryError"), "C extension buffer size overflow");
    return count * size;
}

void *ruby_xrealloc2(void *pointer, size_t count, size_t size) {
    size_t bytes = nat_cext_allocation_size(count, size);
    void *result = realloc(pointer, bytes ? bytes : 1);
    if (!result)
        rb_raise(nat_c_core_class("NoMemoryError"), "failed to allocate C extension buffer");
    return result;
}

void *ruby_xmalloc(size_t size) { return ruby_xrealloc2(NULL, size, 1); }

char *ruby_strdup(const char *string) {
    char *result = strdup(string);
    if (!result)
        rb_memerror();
    return result;
}

void *ruby_xrealloc(void *pointer, size_t size) {
    return ruby_xrealloc2(pointer, size, 1);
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
    // Extensions can call ALLOCV_END even when a local buffer was sufficient.
    if (!RTEST(*owner))
        return;
    WrappedData *wrapped = nat_c_extension_data(*owner);
    free(wrapped->data);
    wrapped->data = NULL;
    *owner = Qnil;
}

extern uint32_t nat_cext_integer_bits(VALUE);
extern bool nat_cext_integer_magnitude_bit(VALUE, uint32_t);
extern bool nat_cext_integer_negative(VALUE);
extern bool nat_cext_integer_negative_power_of_two(VALUE);
extern uint32_t nat_cext_big_to_string(void *, VALUE, int, VALUE *);

VALUE rb_big_cmp(VALUE left, VALUE right) { return rb_funcall(left, rb_intern("<=>"), 1, right); }
VALUE rb_big2str(VALUE value, int base) {
    VALUE result;
    uint32_t status = nat_cext_big_to_string(nat_c_extension_env(), value, base, &result);
    return nat_c_extension_outcome(status, result);
}
bool rb_big_negative_p(VALUE value) { return nat_cext_integer_negative(value); }

size_t rb_absint_size(VALUE value, int *leading_zero_bits) {
    uint32_t bits = nat_cext_integer_bits(rb_to_int(value));
    int remainder = bits % CHAR_BIT;
    if (leading_zero_bits)
        *leading_zero_bits = remainder ? CHAR_BIT - remainder : 0;
    return bits / CHAR_BIT + (remainder != 0);
}

int rb_integer_pack(VALUE value, void *words, size_t word_count, size_t word_size, size_t nails, int flags) {
    int word_order = flags & (INTEGER_PACK_MSWORD_FIRST | INTEGER_PACK_LSWORD_FIRST);
    int byte_order = flags & (INTEGER_PACK_MSBYTE_FIRST | INTEGER_PACK_LSBYTE_FIRST | INTEGER_PACK_NATIVE_BYTE_ORDER);
    const int supported = INTEGER_PACK_BIG_ENDIAN | INTEGER_PACK_LITTLE_ENDIAN | INTEGER_PACK_NATIVE_BYTE_ORDER | INTEGER_PACK_2COMP | INTEGER_PACK_FORCE_GENERIC_IMPLEMENTATION;
    if ((flags & ~supported) || (word_order != INTEGER_PACK_MSWORD_FIRST && word_order != INTEGER_PACK_LSWORD_FIRST && (word_order || word_count > 1)))
        rb_raise(rb_eArgError, "invalid integer pack word order or flags");
    if (byte_order != INTEGER_PACK_MSBYTE_FIRST && byte_order != INTEGER_PACK_LSBYTE_FIRST && byte_order != INTEGER_PACK_NATIVE_BYTE_ORDER)
        rb_raise(rb_eArgError, "invalid integer pack byte order");
    if (!word_size || word_size > SIZE_MAX / CHAR_BIT || nails >= word_size * CHAR_BIT || word_count > SIZE_MAX / (word_size * CHAR_BIT))
        rb_raise(rb_eArgError, "invalid integer pack buffer size");

    VALUE integer = rb_to_int(value);
    size_t magnitude_bits = nat_cext_integer_bits(integer);
    size_t word_bits = word_size * CHAR_BIT - nails;
    size_t capacity = word_count * word_bits;
    bool negative = nat_cext_integer_negative(integer);
    bool complement = negative && (flags & INTEGER_PACK_2COMP);
    bool carry = complement;
    bool most_significant_byte_first = byte_order == INTEGER_PACK_MSBYTE_FIRST;
#ifdef WORDS_BIGENDIAN
    most_significant_byte_first |= byte_order == INTEGER_PACK_NATIVE_BYTE_ORDER;
#endif
    unsigned char *output = words;
    for (size_t word = 0; word < word_count; ++word) {
        size_t word_offset = (word_order == INTEGER_PACK_MSWORD_FIRST ? word_count - 1 - word : word) * word_size;
        for (size_t byte = 0; byte < word_size; ++byte) {
            unsigned char packed = 0;
            for (size_t bit = 0; bit < CHAR_BIT && byte * CHAR_BIT + bit < word_bits; ++bit) {
                size_t position = word * word_bits + byte * CHAR_BIT + bit;
                bool set = position < magnitude_bits && nat_cext_integer_magnitude_bit(integer, (uint32_t)position);
                if (complement) {
                    bool inverted = !set;
                    set = inverted != carry;
                    carry = inverted && carry;
                }
                packed |= (unsigned char)set << bit;
            }
            size_t byte_offset = most_significant_byte_first ? word_size - 1 - byte : byte;
            output[word_offset + byte_offset] = packed;
        }
    }

    if (!magnitude_bits)
        return 0;
    bool overflow = magnitude_bits > capacity;
    if (overflow && complement && magnitude_bits - 1 == capacity && nat_cext_integer_negative_power_of_two(integer))
        overflow = false;
    int result = overflow ? 2 : 1;
    return negative ? -result : result;
}

struct rb_econv_t {
    VALUE object;
};

extern uint32_t nat_cext_econv_prepare_options(void *, VALUE, int *, VALUE *);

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

VALUE rb_str_encode(VALUE value, VALUE encoding, int flags, VALUE options) {
    if (!flags && NIL_P(options))
        return rb_funcall(value, rb_intern("encode"), 1, encoding);

    rb_encoding *destination = rb_find_encoding(encoding);
    rb_encoding *source = rb_enc_get(value);
    rb_econv_t *converter = rb_econv_open_opts(rb_enc_name(source), rb_enc_name(destination), flags, options);
    if (!converter)
        rb_raise(nat_c_core_class("Encoding::ConverterNotFoundError"), "code converter not found (%s to %s)", rb_enc_name(source), rb_enc_name(destination));
    Conversion conversion = { converter, value };
    int state;
    VALUE result = rb_protect(convert_string, (VALUE)(uintptr_t)&conversion, &state);
    rb_econv_close(converter);
    if (state)
        rb_jump_tag(state);
    return result;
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

extern uint32_t nat_cext_get_open_io(void *, VALUE, VALUE *);
extern uint32_t nat_cext_io_stdio(void *, VALUE, VALUE *);
extern uint32_t nat_cext_io_check_mode(void *, VALUE, bool, VALUE *);
extern uint32_t nat_cext_wait_descriptor(void *, int, bool, VALUE *);

rb_io_t *rb_io_get_open_file(VALUE io) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_get_open_io(nat_c_extension_env(), io, &payload);
    nat_rust_gc_lock();
    return (rb_io_t *)(uintptr_t)nat_c_extension_outcome(status, payload);
}

void rb_io_set_nonblock(rb_io_t *io) {
    int fd = rb_io_descriptor((VALUE)(uintptr_t)io);
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || (!(flags & O_NONBLOCK) && fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0))
        rb_sys_fail("fcntl");
}

FILE *rb_io_stdio_file(rb_io_t *io) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_stdio(nat_c_extension_env(), (VALUE)(uintptr_t)io, &payload);
    nat_rust_gc_lock();
    return (FILE *)(uintptr_t)nat_c_extension_outcome(status, payload);
}

static void check_io_mode(rb_io_t *io, bool writable) {
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_io_check_mode(nat_c_extension_env(), (VALUE)(uintptr_t)io, writable, &payload);
    nat_rust_gc_lock();
    nat_c_extension_outcome(status, payload);
}

void rb_io_check_readable(rb_io_t *io) { check_io_mode(io, false); }
void rb_io_check_writable(rb_io_t *io) { check_io_mode(io, true); }

static int wait_descriptor(int descriptor, bool writable) {
    if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)
        return 0;
    VALUE payload;
    nat_rust_gc_unlock();
    uint32_t status = nat_cext_wait_descriptor(nat_c_extension_env(), descriptor, writable, &payload);
    nat_rust_gc_lock();
    return RTEST(nat_c_extension_outcome(status, payload));
}

int rb_io_wait_readable(int descriptor) { return wait_descriptor(descriptor, false); }
int rb_io_wait_writable(int descriptor) { return wait_descriptor(descriptor, true); }

FILE *nat_cext_open_stdio(int descriptor, int mode) {
    // The FILE and Ruby IO share the file position. Owning a duplicate
    // lets the stream be destroyed without taking over the Ruby descriptor.
    int copy = fcntl(descriptor, F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
    if (copy < 0)
        return NULL;
    FILE *stream = fdopen(copy, mode == FMODE_READWRITE ? "r+" : mode == FMODE_WRITABLE ? "w"
                                                                                        : "r");
    if (!stream) {
        int saved_errno = errno;
        close(copy);
        errno = saved_errno;
        return NULL;
    }
    setvbuf(stream, NULL, _IONBF, 0);
    return stream;
}

int nat_cext_poll_io(int descriptor, int wake, bool writable) {
    struct pollfd descriptors[] = {
        { .fd = descriptor, .events = writable ? POLLOUT : POLLIN },
        { .fd = wake, .events = POLLIN },
    };
    int result = poll(descriptors, 2, -1);
    if (result < 0)
        return -1;
    if (descriptors[0].revents & POLLNVAL) {
        errno = EBADF;
        return -1;
    }
    return (descriptors[0].revents ? 1 : 0) | (descriptors[1].revents ? 2 : 0);
}
