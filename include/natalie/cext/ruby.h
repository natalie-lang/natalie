#ifndef NATALIE_CEXT_RUBY_H
#define NATALIE_CEXT_RUBY_H

#include "../../natalie_c_extension.h"
#include <ctype.h>
#include <limits.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef NatCValue VALUE;
typedef NatCValue ID;
typedef VALUE (*rb_alloc_func_t)(VALUE);

#define Qfalse ((VALUE)0)
#define Qnil ((VALUE)4)
#define Qtrue ((VALUE)20)
#define NIL_P(value) ((value) == Qnil)
#define RUBY_Qnil Qnil
#define RB_NIL_P(value) NIL_P(value)

#define RUBY_DEFAULT_FREE ((void (*)(void *)) - 1)
#define RUBY_TYPED_FREE_IMMEDIATELY 0
#define RUBY_TYPED_WB_PROTECTED 0
#define RUBY_TYPED_EMBEDDABLE 1
#define RUBY_TYPED_FROZEN_SHAREABLE 0
#define RB_OBJ_WRITE(owner, slot, value) (*(slot) = (value))

typedef struct rb_data_type_struct {
    const char *wrap_struct_name;
    struct {
        void (*dmark)(void *);
        void (*dfree)(void *);
        size_t (*dsize)(const void *);
        void (*dcompact)(void *);
    } function;
    const struct rb_data_type_struct *parent;
    void *data;
    VALUE flags;
} rb_data_type_t;

ID rb_intern(const char *name);
VALUE rb_require(const char *feature);
void rb_define_method(VALUE owner, const char *name, void *function, int arity);
void rb_define_private_method(VALUE owner, const char *name, void *function, int arity);
void rb_define_singleton_method(VALUE owner, const char *name, void *function, int arity);

static inline void rb_define_module_function(VALUE owner, const char *name, void *function, int arity) {
    rb_define_private_method(owner, name, function, arity);
    rb_define_singleton_method(owner, name, function, arity);
}

void rb_define_alloc_func(VALUE owner, rb_alloc_func_t allocate);
VALUE rb_funcallv(VALUE receiver, ID name, int argc, const VALUE *argv);
VALUE rb_funcall(VALUE receiver, ID name, int argc, ...);
VALUE rb_yield(VALUE argument);
VALUE rb_protect(VALUE (*callback)(VALUE), VALUE argument, int *state);
void rb_jump_tag(int status);
VALUE rb_errinfo(void);
void rb_set_errinfo(VALUE value);
_Noreturn void rb_exc_raise(VALUE value);
_Noreturn void rb_sys_fail(const char *message);

VALUE nat_c_data_make(VALUE klass, const rb_data_type_t *type, size_t size, void **data);
void *rb_check_typeddata(VALUE value, const rb_data_type_t *type);
void rb_gc_mark(VALUE value);
void rb_gc_mark_movable(VALUE value);
VALUE rb_gc_location(VALUE value);
void rb_global_variable(VALUE *value);

#define TypedData_Make_Struct(klass, type, descriptor, pointer) \
    nat_c_data_make((klass), (descriptor), sizeof(type), (void **)&(pointer))
#define TypedData_Get_Struct(value, type, descriptor, pointer) \
    ((pointer) = (type *)rb_check_typeddata((value), (descriptor)))

#define HAVE_STDBOOL_H 1
#define SIZEOF_UINT64_T 8
#define SIZEOF_LONG __SIZEOF_LONG__
#define SIZEOF_LONG_LONG __SIZEOF_LONG_LONG__
#define Qundef ((VALUE)6)
#define RTEST(value) ((value) != Qfalse && !NIL_P(value))
#define RB_TEST(value) RTEST(value)
#define ID2SYM(id) (id)
#define SYM2ID(value) (value)

enum ruby_value_type {
    T_OBJECT = 1,
    T_CLASS,
    T_MODULE,
    T_FLOAT,
    T_STRING,
    T_REGEXP,
    T_ARRAY,
    T_HASH,
    T_STRUCT,
    T_BIGNUM,
    T_FILE,
    T_DATA,
    T_MATCH,
    T_COMPLEX,
    T_RATIONAL,
    T_NIL = 17,
    T_TRUE,
    T_FALSE,
    T_SYMBOL,
    T_FIXNUM,
    T_UNDEF,
};

int rb_type(VALUE value);
#define TYPE(value) rb_type(value)
#define RB_TYPE_P(value, type) (rb_type(value) == (type))
#define RB_BUILTIN_TYPE(value) rb_type(value)
#define RB_STATIC_SYM_P(value) RB_TYPE_P(value, T_SYMBOL)
#define RB_SYMBOL_P(value) RB_STATIC_SYM_P(value)
#define RB_FIXNUM_P(value) (((value) & 1) != 0)
#define RB_FLONUM_P(value) 0
#define RB_SPECIAL_CONST_P(value) (RB_FIXNUM_P(value) || (value) <= Qtrue)
#define FIX2LONG(value) (((int64_t)(value)) >> 1)
#define FIX2INT(value) ((int)FIX2LONG(value))
#define LONG2FIX(value) ((((VALUE)(value)) << 1) | 1)
#define LONG2NUM(value) nat_c_signed(value)
#define ULONG2NUM(value) nat_c_unsigned(value)
#define LL2NUM(value) nat_c_signed(value)
#define ULL2NUM(value) nat_c_unsigned(value)
#define NUM2LONG(value) nat_c_to_long(value)
#define INT2NUM(value) LONG2NUM(value)
#define INT2FIX(value) LONG2FIX(value)
#define DBL2NUM(value) rb_float_new(value)
#define PRIsVALUE "V"
#define PRI_SIZE_PREFIX "l"
#define UNREACHABLE __builtin_unreachable()
#define UNREACHABLE_RETURN(value) return (value)
#define RBIMPL_ATTR_FORMAT(...)
#define RBIMPL_PRINTF_FORMAT
#define RB_GC_GUARD(value) (*(volatile VALUE *)&(value))
#define rb_isalpha(value) isalpha((unsigned char)(value))
#define rb_isdigit(value) isdigit((unsigned char)(value))
#define rb_isxdigit(value) isxdigit((unsigned char)(value))
#define rb_tolower(value) tolower((unsigned char)(value))
#define RB_LIKELY(value) __builtin_expect(!!(value), 1)
#define MEMCPY(dest, src, type, count) memcpy((dest), (src), sizeof(type) * (count))
#define MEMMOVE(dest, src, type, count) memmove((dest), (src), sizeof(type) * (count))

VALUE nat_c_core_class(const char *name);
#define rb_cObject nat_c_core_class("Object")
#define rb_cArray nat_c_core_class("Array")
#define rb_cHash nat_c_core_class("Hash")
#define rb_cIO nat_c_core_class("IO")
#define rb_cFloat nat_c_core_class("Float")
#define rb_cString nat_c_core_class("String")
#define rb_eArgError nat_c_core_class("ArgumentError")
#define rb_eTypeError nat_c_core_class("TypeError")
#define rb_eStandardError nat_c_core_class("StandardError")
#define rb_eIndexError nat_c_core_class("IndexError")
#define rb_eRangeError nat_c_core_class("RangeError")
#define rb_mKernel nat_c_core_class("Kernel")
VALUE nat_c_dispatch_class(VALUE value);
#define RBASIC_CLASS(value) nat_c_dispatch_class(value)
#define CLASS_OF(value) nat_c_dispatch_class(value)

VALUE rb_define_module(const char *name);
VALUE rb_define_module_under(VALUE parent, const char *name);
VALUE rb_define_class(const char *name, VALUE superclass);
VALUE rb_define_class_under(VALUE parent, const char *name, VALUE superclass);
void rb_alias(VALUE owner, ID alias, ID name);
void rb_define_alias(VALUE owner, const char *alias, const char *name);
VALUE rb_const_get(VALUE parent, ID name);
int rb_const_defined(VALUE parent, ID name);
void rb_const_set(VALUE parent, ID name, VALUE value);
void rb_define_const(VALUE parent, const char *name, VALUE value);
VALUE rb_path_to_class(VALUE path);
#define rb_path2class(path) rb_path_to_class(rb_str_new2(path))
void Check_Type(VALUE value, int type);
VALUE rb_class_name(VALUE klass);
VALUE rb_obj_class(VALUE value);
VALUE rb_class_new_instance(int argc, const VALUE *argv, VALUE klass);
int rb_obj_is_kind_of(VALUE value, VALUE klass);
int rb_respond_to(VALUE value, ID method);
VALUE rb_convert_type(VALUE value, int type, const char *name, const char *method);
VALUE rb_ivar_get(VALUE value, ID name);
VALUE rb_ivar_set(VALUE value, ID name, VALUE contents);
VALUE rb_obj_freeze(VALUE value);
VALUE rb_obj_hide(VALUE value);
int rb_obj_frozen_p(VALUE value);
void rb_check_frozen(VALUE value);
#define RB_OBJ_FREEZE(value) rb_obj_freeze(value)
#define RB_OBJ_FROZEN_RAW(value) rb_obj_frozen_p(value)
#define RB_OBJ_WRITTEN(owner, old, value) ((void)0)

VALUE nat_c_signed(int64_t value);
VALUE nat_c_unsigned(uint64_t value);
long nat_c_to_long(VALUE value);
int rb_long2int(long value);
VALUE rb_float_new(double value);
double rb_float_value(VALUE value);
#define RFLOAT_VALUE(value) rb_float_value(value)
double rb_cstr_to_dbl(const char *text, int strict);
VALUE rb_cstr_to_inum(const char *text, int base, int strict);
#define rb_cstr2inum(text, base) rb_cstr_to_inum((text), (base), 0)

long nat_c_array_len(VALUE value);
VALUE nat_c_array_entry(VALUE value, long index);
VALUE rb_ary_new_from_values(long length, const VALUE *values);
VALUE rb_ary_new2(long capacity);
VALUE rb_ary_push(VALUE array, VALUE value);
#define RARRAY_LEN(value) nat_c_array_len(value)
#define RARRAY_AREF(value, index) nat_c_array_entry(value, index)
VALUE rb_hash_new(void);
VALUE rb_check_hash_type(VALUE value);
VALUE rb_hash_aset(VALUE hash, VALUE key, VALUE value);
size_t nat_c_hash_len(VALUE value);
#define RHASH_SIZE(value) nat_c_hash_len(value)
void rb_hash_foreach(VALUE hash, int (*callback)(VALUE, VALUE, VALUE), VALUE argument);
#define ST_CONTINUE 0

VALUE rb_str_new(const char *bytes, long length);
VALUE rb_str_new2(const char *text);
#define rb_str_new_cstr rb_str_new2
VALUE rb_utf8_str_new(const char *bytes, long length);
VALUE rb_str_buf_new(long capacity);
VALUE rb_str_tmp_new(long length);
VALUE rb_str_dup(VALUE value);
VALUE rb_str_new_frozen(VALUE value);
VALUE rb_str_new_shared(VALUE value);
VALUE rb_str_freeze(VALUE value);
VALUE rb_str_intern(VALUE value);
VALUE rb_sym2str(VALUE symbol);
VALUE rb_string_value(VALUE *value);
VALUE rb_str_append(VALUE string, VALUE suffix);
VALUE rb_str_concat(VALUE string, VALUE suffix);
VALUE rb_str_cat(VALUE string, const char *bytes, long length);
VALUE rb_str_cat2(VALUE string, const char *text);
VALUE rb_str_dump(VALUE value);
VALUE rb_str_substr(VALUE value, long start, long length);
void rb_str_modify(VALUE value);
void rb_str_set_len(VALUE value, long length);
char *rb_string_ptr(VALUE value);
long rb_string_len(VALUE value);
#define StringValue(value) rb_string_value(&(value))
#define RSTRING_PTR(value) rb_string_ptr(value)
#define RSTRING_LEN(value) rb_string_len(value)
#define RSTRING_GETMEM(value, ptr, len) ((ptr) = RSTRING_PTR(value), (len) = RSTRING_LEN(value))

VALUE rb_inspect(VALUE value);
#define RSTRUCT_GET(value, index) rb_funcall((value), rb_intern("[]"), 1, LONG2FIX(index))
int rb_proc_arity(VALUE value);
VALUE rb_proc_call_with_block(VALUE value, int argc, const VALUE *argv, VALUE block);
VALUE rb_io_write(VALUE io, VALUE string);
VALUE rb_io_flush(VALUE io);
VALUE rb_ensure(NatCProtected body, VALUE argument, NatCProtected cleanup, VALUE data);
VALUE rb_rescue(NatCProtected body, VALUE argument, VALUE (*rescue)(VALUE, VALUE), VALUE data);
VALUE rb_exc_new_str(VALUE klass, VALUE message);
VALUE rb_sprintf(const char *format, ...);
VALUE rb_vsprintf(const char *format, va_list args);
VALUE rb_str_catf(VALUE value, const char *format, ...);
_Noreturn void rb_raise(VALUE klass, const char *format, ...);
void rb_warn(const char *format, ...);
void rb_warning(const char *format, ...);
_Noreturn void rb_memerror(void);
int rb_check_arity(int argc, int min, int max);
int rb_scan_args(int argc, const VALUE *argv, const char *format, ...);
int rb_get_kwargs(VALUE hash, const ID *names, int required, int optional, VALUE *values);

void ruby_xfree(void *pointer);
void *ruby_xrealloc2(void *pointer, size_t count, size_t size);
#define ALLOC_N(type, count) ((type *)ruby_xrealloc2(NULL, (count), sizeof(type)))
void *nat_c_alloc_tmp(VALUE *buffer, size_t count, size_t size);
void nat_c_free_tmp(VALUE *buffer);
#define ALLOCV_N(type, buffer, count) ((type *)nat_c_alloc_tmp(&(buffer), (count), sizeof(type)))
#define ALLOCV_END(buffer) nat_c_free_tmp(&(buffer))
#define RB_ALLOCV_N(type, buffer, count) ALLOCV_N(type, buffer, count)
#define RB_ALLOCV_END(buffer) ALLOCV_END(buffer)

#endif
