#ifndef NATALIE_CEXT_RUBY_H
#define NATALIE_CEXT_RUBY_H

#include "../../natalie_c_extension.h"
#include "ruby/config.h"
#include "ruby/missing.h"
#include "ruby/st.h"
#include <assert.h>
#include <ctype.h>
#include <errno.h>
#include <inttypes.h>
#include <limits.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#ifdef __cplusplus
extern "C" {
#endif

#define RUBY_FUNC_EXPORTED __attribute__((visibility("default")))
#define STRINGIZE0(value) #value
#define STRINGIZE(value) STRINGIZE0(value)

typedef NatCValue VALUE;
typedef intptr_t SIGNED_VALUE;
typedef NatCValue ID;
typedef VALUE (*rb_alloc_func_t)(VALUE);

#define Qfalse ((VALUE)0)
#define Qnil ((VALUE)4)
#define Qtrue ((VALUE)20)
#define NIL_P(value) ((value) == Qnil)
#define RUBY_Qnil Qnil
#define RUBY_Qtrue Qtrue
#define RUBY_Qfalse Qfalse
#define RB_NIL_P(value) NIL_P(value)

#define RUBY_DEFAULT_FREE ((void (*)(void *)) - 1)
#define RUBY_TYPED_DEFAULT_FREE RUBY_DEFAULT_FREE
#define RUBY_TYPED_FREE_IMMEDIATELY 0
#define RUBY_TYPED_WB_PROTECTED 0
#define RUBY_TYPED_EMBEDDABLE 1
#define RUBY_TYPED_FROZEN_SHAREABLE 0
#define RB_OBJ_WRITE(owner, slot, value) (*(slot) = (value))

typedef void (*RUBY_DATA_FUNC)(void *);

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
const char *rb_id2name(ID id);
#define rb_intern_const(name) rb_intern(name)
#define RUBY_CONST_ID(identifier, name) ((identifier) = rb_intern_const(name))
#define CONST_ID(identifier, name) RUBY_CONST_ID(identifier, name)
VALUE rb_require(const char *feature);
void rb_define_method(VALUE owner, const char *name, void *function, int arity);
void rb_define_private_method(VALUE owner, const char *name, void *function, int arity);
void rb_define_protected_method(VALUE owner, const char *name, void *function, int arity);
void rb_define_singleton_method(VALUE owner, const char *name, void *function, int arity);

static inline void rb_define_module_function(VALUE owner, const char *name, void *function, int arity) {
    rb_define_private_method(owner, name, function, arity);
    rb_define_singleton_method(owner, name, function, arity);
}

#ifdef __cplusplus
#define rb_define_method(owner, name, function, arity) rb_define_method(owner, name, reinterpret_cast<void *>(function), arity)
#define rb_define_private_method(owner, name, function, arity) rb_define_private_method(owner, name, reinterpret_cast<void *>(function), arity)
#define rb_define_protected_method(owner, name, function, arity) rb_define_protected_method(owner, name, reinterpret_cast<void *>(function), arity)
#define rb_define_singleton_method(owner, name, function, arity) rb_define_singleton_method(owner, name, reinterpret_cast<void *>(function), arity)
#define rb_define_module_function(owner, name, function, arity) rb_define_module_function(owner, name, reinterpret_cast<void *>(function), arity)
#endif

void rb_define_alloc_func(VALUE owner, rb_alloc_func_t allocate);
void rb_undef_alloc_func(VALUE owner);
void rb_include_module(VALUE owner, VALUE module);
void rb_extend_object(VALUE object, VALUE module);
VALUE rb_gv_get(const char *name);
#define ruby_verbose rb_gv_get("$VERBOSE")
VALUE rb_f_sprintf(int argc, const VALUE *argv);
void rb_undef_method(VALUE owner, const char *name);
VALUE rb_apply(VALUE receiver, ID name, VALUE args);
VALUE rb_funcallv(VALUE receiver, ID name, int argc, const VALUE *argv);
#define rb_funcall2 rb_funcallv
#define rb_funcall3 rb_funcallv
VALUE rb_funcallv_kw(VALUE receiver, ID name, int argc, const VALUE *argv, int keywords);
VALUE rb_funcall(VALUE receiver, ID name, int argc, ...);
VALUE rb_check_funcall(VALUE receiver, ID name, int argc, const VALUE *argv);
VALUE rb_call_super(int argc, const VALUE *argv);
VALUE rb_yield(VALUE argument);
VALUE rb_yield_values2(int argc, const VALUE *argv);
#define RB_BLOCK_CALL_FUNC_ARGLIST(yielded, data) VALUE yielded, VALUE data, int argc, const VALUE *argv, VALUE blockarg
typedef VALUE rb_block_call_func(RB_BLOCK_CALL_FUNC_ARGLIST(yielded, data));
typedef rb_block_call_func *rb_block_call_func_t;
VALUE rb_block_call(VALUE receiver, ID method, int argc, const VALUE *argv, rb_block_call_func_t callback, VALUE data);
VALUE rb_block_call_kw(VALUE receiver, ID method, int argc, const VALUE *argv, rb_block_call_func_t callback, VALUE data, int keywords);
VALUE rb_catch(const char *tag, rb_block_call_func_t callback, VALUE data);
VALUE rb_catch_obj(VALUE tag, rb_block_call_func_t callback, VALUE data);
NAT_C_NORETURN void rb_throw_obj(VALUE tag, VALUE value);
NAT_C_NORETURN void rb_iter_break(void);
NAT_C_NORETURN void rb_iter_break_value(VALUE value);
VALUE rb_protect(VALUE (*callback)(VALUE), VALUE argument, int *state);
void rb_jump_tag(int status);
VALUE rb_errinfo(void);
void rb_set_errinfo(VALUE value);
NAT_C_NORETURN void rb_exc_raise(VALUE value);
NAT_C_NORETURN void rb_sys_fail(const char *message);

VALUE nat_c_data_make(VALUE klass, const rb_data_type_t *type, size_t size, void **data);
VALUE nat_c_data_wrap(VALUE klass, const rb_data_type_t *type, void *data);
VALUE *nat_c_data_flags(VALUE value);
void **nat_c_data_pointer(VALUE value);
int rb_typeddata_is_kind_of(VALUE value, const rb_data_type_t *type);
void *rb_check_typeddata(VALUE value, const rb_data_type_t *type);
void rb_gc_mark(VALUE value);
void rb_gc_register_mark_object(VALUE value);
int rb_during_gc(void);
void rb_gc_mark_movable(VALUE value);
VALUE rb_gc_location(VALUE value);
void rb_global_variable(VALUE *value);
void rb_gc_register_address(VALUE *value);
void rb_gc_unregister_address(VALUE *value);

#define TypedData_Make_Struct(klass, type, descriptor, pointer) \
    nat_c_data_make((klass), (descriptor), sizeof(type), (void **)&(pointer))
#define TypedData_Get_Struct(value, type, descriptor, pointer) \
    ((pointer) = (type *)rb_check_typeddata((value), (descriptor)))
#define TypedData_Wrap_Struct(klass, descriptor, pointer) nat_c_data_wrap((klass), (descriptor), (pointer))
#define DATA_PTR(value) (*nat_c_data_pointer(value))
#define RTYPEDDATA_DATA(value) DATA_PTR(value)
#define RTYPEDDATA_GET_DATA(value) RTYPEDDATA_DATA(value)
VALUE rb_data_typed_object_zalloc(VALUE klass, size_t size, const rb_data_type_t *type);

#define Qundef ((VALUE)6)
static inline bool rb_test(VALUE value) { return value != Qfalse && !NIL_P(value); }
#define RTEST(value) rb_test(value)
#define RB_TEST(value) RTEST(value)
static inline VALUE rb_id2sym(ID id) { return id; }
#define ID2SYM(id) (id)
#define SYM2ID(value) (value)
#define rb_sym2id(value) SYM2ID(value)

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

#define RUBY_T_STRING T_STRING
int rb_type(VALUE value);
#define TYPE(value) rb_type(value)
#define RB_TYPE_P(value, type) (rb_type(value) == (type))
#define RB_BUILTIN_TYPE(value) rb_type(value)
#define RB_STATIC_SYM_P(value) RB_TYPE_P(value, T_SYMBOL)
#define RB_SYMBOL_P(value) RB_STATIC_SYM_P(value)
#define SYMBOL_P(value) RB_SYMBOL_P(value)
#define RB_FIXNUM_P(value) (((value) & 1) != 0)
#define FIXNUM_P(value) RB_FIXNUM_P(value)
#define FIXNUM_MAX (INT64_MAX / 2)
#define FIXNUM_MIN (INT64_MIN / 2)
#define RB_INTEGER_TYPE_P(value) (RB_FIXNUM_P(value) || RB_TYPE_P(value, T_BIGNUM))
#define RB_FLOAT_TYPE_P(value) RB_TYPE_P(value, T_FLOAT)
#define RB_FLONUM_P(value) 0
#define RB_SPECIAL_CONST_P(value) (RB_FIXNUM_P(value) || (value) <= Qtrue)
#define rb_special_const_p(value) RB_SPECIAL_CONST_P(value)
#define FIX2LONG(value) (((int64_t)(value)) >> 1)
#define RB_FIX2LONG(value) FIX2LONG(value)
#define FIX2INT(value) ((int)FIX2LONG(value))
#define FIX2ULONG(value) ((unsigned long)FIX2LONG(value))
#define LONG2FIX(value) ((((VALUE)(value)) << 1) | 1)
#define LONG2NUM(value) nat_c_signed(value)
#define ULONG2NUM(value) nat_c_unsigned(value)
#define LL2NUM(value) nat_c_signed(value)
#define ULL2NUM(value) nat_c_unsigned(value)
#define NUM2LONG(value) nat_c_to_long(value)
#define RB_NUM2LONG(value) NUM2LONG(value)
#define NUM2ULONG(value) rb_num2ulong(value)
#define NUM2UINT(value) rb_num2uint(value)
#define NUM2USHORT(value) rb_num2ushort(value)
#define NUM2LL(value) ((long long)nat_c_to_long(value))
#define NUM2TIMET(value) ((time_t)NUM2LL(value))
#define TIMET2NUM(value) LL2NUM(value)
#define NUM2ULL(value) rb_num2ull(value)
unsigned long rb_num2ulong(VALUE value);
unsigned int rb_num2uint(VALUE value);
unsigned short rb_num2ushort(VALUE value);
unsigned long long rb_num2ull(VALUE value);
#define rb_uint2inum(value) ULONG2NUM(value)
#define rb_int2inum(value) LONG2NUM(value)
#define NUM2INT(value) rb_long2int(NUM2LONG(value))
#define NUM2DBL(value) rb_num2dbl(value)
#define NUM2SIZET(value) ((size_t)NUM2LONG(value))
#define UINT2NUM(value) ULONG2NUM(value)
#define SIZET2NUM(value) ULONG2NUM(value)
#define SSIZET2NUM(value) LL2NUM(value)
#define NUM2SSIZET(value) ((ssize_t)NUM2LL(value))
VALUE rb_big_cmp(VALUE left, VALUE right);
VALUE rb_big2str(VALUE value, int base);
bool rb_big_negative_p(VALUE value);
#define RBIGNUM_NEGATIVE_P(value) rb_big_negative_p(value)
#define RBIGNUM_POSITIVE_P(value) (!RBIGNUM_NEGATIVE_P(value))
#define rb_big2ll(value) NUM2LL(value)
#define rb_big2ull(value) NUM2ULL(value)
#define rb_ll2inum(value) LL2NUM(value)
#define rb_ull2inum(value) ULL2NUM(value)
#define INTEGER_PACK_MSWORD_FIRST 0x01
#define INTEGER_PACK_LSWORD_FIRST 0x02
#define INTEGER_PACK_MSBYTE_FIRST 0x10
#define INTEGER_PACK_LSBYTE_FIRST 0x20
#define INTEGER_PACK_NATIVE_BYTE_ORDER 0x40
#define INTEGER_PACK_2COMP 0x80
#define INTEGER_PACK_FORCE_GENERIC_IMPLEMENTATION 0x400
#define INTEGER_PACK_LITTLE_ENDIAN (INTEGER_PACK_LSWORD_FIRST | INTEGER_PACK_LSBYTE_FIRST)
#define INTEGER_PACK_BIG_ENDIAN (INTEGER_PACK_MSWORD_FIRST | INTEGER_PACK_MSBYTE_FIRST)
size_t rb_absint_size(VALUE value, int *leading_zero_bits);
int rb_integer_pack(VALUE value, void *words, size_t word_count, size_t word_size, size_t nails, int flags);
#define CHR2FIX(value) INT2FIX((unsigned char)(value))
#define OBJ_FROZEN_RAW(value) RB_OBJ_FROZEN_RAW(value)
#define OBJ_FROZEN(value) rb_obj_frozen_p(value)
#define RB_OBJ_FROZEN(value) rb_obj_frozen_p(value)
#define OBJ_FREEZE_RAW(value) rb_obj_freeze(value)
#define OBJ_FREEZE(value) rb_obj_freeze(value)
#define RUBY_ASSERT(condition) assert(condition)
#define rb_strlen_lit(value) (sizeof(value) - 1)
#define INT2NUM(value) LONG2NUM(value)
#define INT2FIX(value) LONG2FIX(value)
#define DBL2NUM(value) rb_float_new(value)
#define PRIsVALUE "V"
#define PRIdVALUE PRId64
#define PRI_SIZE_PREFIX "l"
#define PRIuSIZE "zu"
#define PRIdSIZE "zd"
#define NORETURN(declaration) NAT_C_NORETURN declaration
#define PUREFUNC(declaration) declaration __attribute__((pure))
#define RB_UNUSED_VAR(declaration) declaration __attribute__((unused))
#define PRINTF_ARGS(declaration, format, arguments) declaration
#define ASSUME(condition)                          \
    do {                                           \
        if (!(condition)) __builtin_unreachable(); \
    } while (0)
#define UNREACHABLE __builtin_unreachable()
#define UNREACHABLE_RETURN(value) return (value)
#define RBIMPL_ATTR_FORMAT(...)
#define RBIMPL_PRINTF_FORMAT
#define RUBY_EXTERN extern
#define RB_GC_GUARD(value) (*(volatile VALUE *)&(value))
#define rb_isalpha(value) isalpha((unsigned char)(value))
#define rb_isdigit(value) isdigit((unsigned char)(value))
#define rb_isxdigit(value) isxdigit((unsigned char)(value))
#define rb_tolower(value) tolower((unsigned char)(value))
#define ISDIGIT(value) rb_isdigit(value)
#define ISSPACE(value) isspace((unsigned char)(value))
#define ISLOWER(value) islower((unsigned char)(value))
#define ISUPPER(value) isupper((unsigned char)(value))
#define TOLOWER(value) rb_tolower(value)
#define TOUPPER(value) toupper((unsigned char)(value))
#define STRNCASECMP strncasecmp
#define STRTOUL strtoul
#define RB_LIKELY(value) __builtin_expect(!!(value), 1)
#define RB_UNLIKELY(value) __builtin_expect(!!(value), 0)
#define MEMCPY(dest, src, type, count) memcpy((dest), (src), sizeof(type) * (count))
#define MEMMOVE(dest, src, type, count) memmove((dest), (src), sizeof(type) * (count))
#define MEMZERO(dest, type, count) memset((dest), 0, sizeof(type) * (count))
#define MEMCMP(x, y, type, count) memcmp((x), (y), sizeof(type) * (count))

VALUE nat_c_core_class(const char *name);
typedef pid_t rb_pid_t;

#define rb_cClass nat_c_core_class("Class")
#define rb_cObject nat_c_core_class("Object")
#define rb_cBasicObject nat_c_core_class("BasicObject")
#define rb_cInteger nat_c_core_class("Integer")
#define rb_cSymbol nat_c_core_class("Symbol")
#define rb_cEncoding nat_c_core_class("Encoding")
#define rb_cArray nat_c_core_class("Array")
#define rb_cHash nat_c_core_class("Hash")
#define rb_cIO nat_c_core_class("IO")
#define rb_cFloat nat_c_core_class("Float")
#define rb_cNumeric nat_c_core_class("Numeric")
#define rb_cRandom nat_c_core_class("Random")
#define rb_cRational nat_c_core_class("Rational")
#define rb_cTime nat_c_core_class("Time")
#define rb_cString nat_c_core_class("String")
#define rb_cStruct nat_c_core_class("Struct")
#define rb_eArgError nat_c_core_class("ArgumentError")
#define rb_eTypeError nat_c_core_class("TypeError")
#define rb_eStandardError nat_c_core_class("StandardError")
#define rb_eException nat_c_core_class("Exception")
#define rb_eIndexError nat_c_core_class("IndexError")
#define rb_eNotImpError nat_c_core_class("NotImplementedError")
#define rb_eNoMemError nat_c_core_class("NoMemoryError")
#define rb_eRuntimeError nat_c_core_class("RuntimeError")
#define rb_eNoMethodError nat_c_core_class("NoMethodError")
#define rb_eFrozenError nat_c_core_class("FrozenError")
#define rb_eEOFError nat_c_core_class("EOFError")
#define rb_eRangeError nat_c_core_class("RangeError")
#define rb_eFloatDomainError nat_c_core_class("FloatDomainError")
#define rb_eZeroDivError nat_c_core_class("ZeroDivisionError")
#define rb_eIOError nat_c_core_class("IOError")
#define rb_eSysStackError nat_c_core_class("SystemStackError")
#define rb_mKernel nat_c_core_class("Kernel")
#define rb_mEnumerable nat_c_core_class("Enumerable")
#define rb_mComparable nat_c_core_class("Comparable")
#define rb_define_global_function(name, function, arity) rb_define_module_function(rb_mKernel, name, function, arity)
VALUE nat_c_dispatch_class(VALUE value);
#define RBASIC_CLASS(value) nat_c_dispatch_class(value)
#define CLASS_OF(value) nat_c_dispatch_class(value)
#define rb_class_of(value) CLASS_OF(value)
VALUE rb_class_inherited_p(VALUE child, VALUE parent);

VALUE rb_define_module(const char *name);
VALUE rb_define_module_under(VALUE parent, const char *name);
VALUE rb_define_class(const char *name, VALUE superclass);
void rb_define_attr(VALUE owner, const char *name, int read, int write);
VALUE rb_define_class_under(VALUE parent, const char *name, VALUE superclass);
void rb_alias(VALUE owner, ID alias, ID name);
void rb_define_alias(VALUE owner, const char *alias, const char *name);
VALUE rb_const_get(VALUE parent, ID name);
VALUE rb_const_get_at(VALUE parent, ID name);
int rb_const_defined(VALUE parent, ID name);
void rb_const_set(VALUE parent, ID name, VALUE value);
VALUE rb_const_remove(VALUE parent, ID name);
void rb_define_const(VALUE parent, const char *name, VALUE value);
VALUE rb_path_to_class(VALUE path);
#define rb_path2class(path) rb_path_to_class(rb_str_new2(path))
void Check_Type(VALUE value, int type);
VALUE rb_class_name(VALUE klass);
const char *rb_class2name(VALUE klass);
const char *rb_obj_classname(VALUE value);
VALUE rb_thread_current(void);
VALUE rb_thread_local_aref(VALUE thread, ID key);
VALUE rb_thread_local_aset(VALUE thread, ID key, VALUE value);
VALUE rb_class_superclass(VALUE klass);
VALUE rb_singleton_class(VALUE value);
VALUE rb_obj_class(VALUE value);
void rb_obj_call_init(VALUE object, int argc, const VALUE *argv);
VALUE rb_class_new_instance(int argc, const VALUE *argv, VALUE klass);
VALUE rb_struct_new(VALUE klass, ...);
VALUE rb_struct_define_under(VALUE owner, const char *name, ...);
VALUE rb_struct_define(const char *name, ...);
VALUE rb_f_notimplement(int argc, const VALUE *argv, VALUE receiver);
#define RB_NO_KEYWORDS 0
#define RB_PASS_KEYWORDS 1
#define RB_PASS_CALLED_KEYWORDS 2
VALUE rb_class_new_instance_kw(int argc, const VALUE *argv, VALUE klass, int keywords);
int rb_obj_is_kind_of(VALUE value, VALUE klass);
VALUE rb_obj_is_instance_of(VALUE value, VALUE klass);
int rb_respond_to(VALUE value, ID method);
VALUE rb_convert_type(VALUE value, int type, const char *name, const char *method);
VALUE rb_check_convert_type(VALUE value, int type, const char *name, const char *method);
#define rb_check_array_type(value) rb_check_convert_type((value), T_ARRAY, "Array", "to_ary")
VALUE rb_Integer(VALUE value);
VALUE rb_String(VALUE value);
VALUE rb_to_int(VALUE value);
VALUE rb_to_symbol(VALUE value);
VALUE rb_ivar_defined(VALUE value, ID name);
VALUE rb_ivar_get(VALUE value, ID name);
VALUE rb_obj_alloc(VALUE klass);
VALUE rb_obj_dup(VALUE value);
#define rb_attr_get(value, name) rb_ivar_get((value), (name))
VALUE rb_ivar_set(VALUE value, ID name, VALUE contents);
#define rb_iv_get(value, name) rb_ivar_get((value), rb_intern(name))
#define rb_iv_set(value, name, contents) rb_ivar_set((value), rb_intern(name), (contents))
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
double rb_num2dbl(VALUE value);
int rb_cmpint(VALUE result, VALUE left, VALUE right);
VALUE rb_num_coerce_cmp(VALUE left, VALUE right, ID operation);
VALUE rb_num_coerce_bin(VALUE left, VALUE right, ID operation);
VALUE rb_num_coerce_relop(VALUE left, VALUE right, ID operation);
VALUE rb_Rational(VALUE numerator, VALUE denominator);
#define rb_Rational1(numerator) rb_Rational(numerator, INT2FIX(1))
VALUE rb_rational_new1(VALUE numerator);
VALUE rb_rational_new2(VALUE numerator, VALUE denominator);
VALUE rb_rational_new(VALUE numerator, VALUE denominator);
VALUE rb_rational_num(VALUE rational);
VALUE rb_rational_den(VALUE rational);
void rb_must_asciicompat(VALUE value);
#define RFLOAT_VALUE(value) rb_float_value(value)
double rb_cstr_to_dbl(const char *text, int strict);
VALUE rb_cstr_to_inum(const char *text, int base, int strict);
VALUE rb_str_to_inum(VALUE string, int base, int strict);
#define rb_cstr2inum(text, base) rb_cstr_to_inum((text), (base), 0)

long nat_c_array_len(VALUE value);
const VALUE *rb_array_const_ptr(VALUE array);
VALUE nat_c_array_entry(VALUE value, long index);
VALUE rb_ary_new_from_values(long length, const VALUE *values);
VALUE rb_ary_dup(VALUE array);
VALUE rb_ary_includes(VALUE array, VALUE value);
VALUE rb_ary_delete(VALUE array, VALUE item);
VALUE rb_ary_delete_at(VALUE array, long index);
VALUE rb_ary_join(VALUE array, VALUE separator);
#define rb_assoc_new(key, value) rb_ary_new3(2, (key), (value))
#define rb_ary_new4 rb_ary_new_from_values
#define rb_ary_new_capa rb_ary_new2
#define rb_ary_tmp_new rb_ary_new2
VALUE rb_ary_entry(VALUE array, long index);
VALUE rb_ary_subseq(VALUE array, long start, long length);
VALUE rb_ary_pop(VALUE array);
VALUE rb_ary_new2(long capacity);
VALUE rb_ary_push(VALUE array, VALUE value);
void rb_ary_store(VALUE array, long index, VALUE value);
VALUE rb_ary_new3(long length, ...);
#define rb_ary_new_from_args rb_ary_new3
#define rb_ary_new() rb_ary_new2(0)
#define rb_ary_freeze(value) rb_obj_freeze(value)
#define RARRAY_LEN(value) nat_c_array_len(value)
static inline long rb_array_len(VALUE value) { return RARRAY_LEN(value); }
#define RARRAY_LENINT(value) rb_long2int(RARRAY_LEN(value))
#define RARRAY_CONST_PTR(value) rb_array_const_ptr(value)
#define RARRAY_AREF(value, index) nat_c_array_entry(value, index)
VALUE rb_hash_new(void);
void rb_hash_set_ifnone(VALUE hash, VALUE value);
#define RHASH_SET_IFNONE(hash, value) rb_hash_set_ifnone((hash), (value))
VALUE rb_check_hash_type(VALUE value);
VALUE rb_hash_aset(VALUE hash, VALUE key, VALUE value);
VALUE rb_hash_aref(VALUE hash, VALUE key);
VALUE rb_hash_lookup2(VALUE hash, VALUE key, VALUE fallback);
#define rb_hash_lookup(hash, key) rb_hash_lookup2((hash), (key), Qnil)
VALUE rb_hash_delete(VALUE hash, VALUE key);
VALUE rb_hash(VALUE value);
void rb_copy_generic_ivar(VALUE destination, VALUE source);
VALUE rb_marshal_load(VALUE string);
st_index_t rb_memhash(const void *bytes, long length);
#define ST2FIX(value) LONG2FIX((value) & FIXNUM_MAX)
size_t nat_c_hash_len(VALUE value);
#define RHASH_SIZE(value) nat_c_hash_len(value)
void rb_hash_foreach(VALUE hash, int (*callback)(VALUE, VALUE, VALUE), VALUE argument);
VALUE rb_hash_dup(VALUE hash);
VALUE rb_hash_clear(VALUE hash);
#define rb_hash_freeze(value) rb_obj_freeze(value)

VALUE rb_str_new(const char *bytes, long length);
VALUE rb_str_new2(const char *text);
#define rb_str_new_cstr rb_str_new2
#define rb_str_new_lit(value) rb_str_new((value), rb_strlen_lit(value))
VALUE rb_locale_str_new_cstr(const char *string);
VALUE rb_filesystem_str_new_cstr(const char *string);
VALUE rb_filesystem_str_new(const char *bytes, long length);
VALUE rb_utf8_str_new(const char *bytes, long length);
VALUE rb_utf8_str_new_cstr(const char *bytes);
VALUE rb_utf8_str_new_static(const char *bytes, long length);
VALUE rb_str_buf_new(long capacity);
size_t rb_str_capacity(VALUE string);
VALUE rb_str_locktmp(VALUE string);
VALUE rb_str_unlocktmp(VALUE string);
VALUE rb_str_tmp_new(long length);
VALUE rb_str_dup(VALUE value);
VALUE rb_str_new_frozen(VALUE value);
#define rb_str_new4 rb_str_new_frozen
VALUE rb_str_drop_bytes(VALUE value, long length);
VALUE rb_str_equal(VALUE value, VALUE other);
VALUE rb_str_new_shared(VALUE value);
VALUE rb_str_freeze(VALUE value);
VALUE rb_str_intern(VALUE value);
VALUE rb_sym2str(VALUE symbol);
VALUE rb_string_value(volatile VALUE *value);
VALUE rb_str_append(VALUE string, VALUE suffix);
VALUE rb_str_plus(VALUE string, VALUE suffix);
VALUE rb_str_concat(VALUE string, VALUE suffix);
VALUE rb_str_cat(VALUE string, const char *bytes, long length);
VALUE rb_str_cat2(VALUE string, const char *text);
#define rb_str_buf_cat2 rb_str_cat2
#define rb_str_cat_cstr rb_str_cat2
#define rb_str_buf_cat rb_str_cat
VALUE rb_str_dump(VALUE value);
VALUE rb_str_inspect(VALUE value);
VALUE rb_str_resurrect(VALUE value);
VALUE rb_str_to_str(VALUE value);
VALUE rb_time_new(time_t seconds, long microseconds);
VALUE rb_str_substr(VALUE value, long start, long length);
VALUE rb_obj_as_string(VALUE value);
VALUE rb_check_string_type(VALUE value);
void rb_str_modify_expand(VALUE value, long extra);
VALUE rb_str_resize(VALUE value, long length);
VALUE rb_str_replace(VALUE value, VALUE replacement);
VALUE rb_str_split(VALUE value, const char *separator);
int nat_c_string_chilled(VALUE value);
#define rb_str_buf_append rb_str_append
VALUE rb_str_subseq(VALUE value, long start, long length);
VALUE rb_str_format(int argc, const VALUE *argv, VALUE format);
VALUE rb_usascii_str_new(const char *bytes, long length);
#define rb_usascii_str_new2(text) rb_usascii_str_new((text), strlen(text))
void rb_str_modify(VALUE value);
void rb_str_set_len(VALUE value, long length);
char *rb_string_ptr(VALUE value);
long rb_string_len(VALUE value);
#define StringValue(value) rb_string_value(&(value))
#define StringValuePtr(value) RSTRING_PTR(StringValue(value))
char *rb_string_value_cstr(volatile VALUE *value);
#define StringValueCStr(value) rb_string_value_cstr(&(value))
#define RSTRING_PTR(value) rb_string_ptr(value)
#define RSTRING_LENINT(value) rb_long2int(RSTRING_LEN(value))
#define RSTRING_LEN(value) rb_string_len(value)
#define RSTRING_END(value) (RSTRING_PTR(value) + RSTRING_LEN(value))
#define RSTRING_GETMEM(value, ptr, len) ((ptr) = RSTRING_PTR(value), (len) = RSTRING_LEN(value))

VALUE rb_inspect(VALUE value);
#define RSTRUCT_GET(value, index) rb_funcall((value), rb_intern("[]"), 1, LONG2FIX(index))
int rb_proc_arity(VALUE value);
VALUE rb_obj_is_proc(VALUE value);
VALUE rb_proc_call_with_block(VALUE value, int argc, const VALUE *argv, VALUE block);
VALUE rb_io_write(VALUE io, VALUE string);
VALUE rb_io_flush(VALUE io);
int rb_block_given_p(void);
void rb_need_block(void);
VALUE rb_block_proc(void);
VALUE nat_c_enumerator(VALUE receiver, int argc, const VALUE *argv);
#define RETURN_ENUMERATOR(receiver, argc, argv)                                       \
    do {                                                                              \
        if (!rb_block_given_p()) return nat_c_enumerator((receiver), (argc), (argv)); \
    } while (0)
VALUE rb_ensure(NatCProtected body, VALUE argument, NatCProtected cleanup, VALUE data);
VALUE rb_rescue(NatCProtected body, VALUE argument, VALUE (*rescue)(VALUE, VALUE), VALUE data);
VALUE rb_rescue2(NatCProtected body, VALUE argument, VALUE (*rescue)(VALUE, VALUE), VALUE data, ...);
VALUE rb_exc_new_str(VALUE klass, VALUE message);
VALUE rb_exc_new_cstr(VALUE klass, const char *message);
#define rb_exc_new2 rb_exc_new_cstr
#define rb_exc_new3 rb_exc_new_str
void rb_exc_set_message(VALUE exception, VALUE message);
VALUE rb_sprintf(const char *format, ...);
VALUE rb_vsprintf(const char *format, va_list args);
VALUE rb_str_catf(VALUE value, const char *format, ...);
NAT_C_NORETURN void rb_raise(VALUE klass, const char *format, ...);
NAT_C_NORETURN void rb_fatal(const char *format, ...);
void rb_warn(const char *format, ...);
void rb_warning(const char *format, ...);
int ruby_stack_check(void);
NAT_C_NORETURN void rb_bug(const char *format, ...);
NAT_C_NORETURN void rb_error_arity(int argc, int min, int max);
NAT_C_NORETURN void rb_eof_error(void);
NAT_C_NORETURN void rb_notimplement(void);
NAT_C_NORETURN void rb_syserr_fail(int code, const char *message);
NAT_C_NORETURN void rb_syserr_fail_str(int code, VALUE message);
void rb_lastline_set(VALUE line);
#define NUM2CHR(value) (RB_TYPE_P((value), T_STRING) ? (unsigned char)RSTRING_PTR(value)[0] : (unsigned char)NUM2INT(value))
NAT_C_NORETURN void rb_memerror(void);
#define UNLIMITED_ARGUMENTS (-1)
int rb_check_arity(int argc, int min, int max);
int rb_scan_args(int argc, const VALUE *argv, const char *format, ...);
#define RB_SCAN_ARGS_PASS_CALLED_KEYWORDS 0
#define RB_SCAN_ARGS_KEYWORDS 1
#define RB_SCAN_ARGS_LAST_HASH_KEYWORDS 3
int rb_scan_args_kw(int keyword_mode, int argc, const VALUE *argv, const char *format, ...);
int rb_get_kwargs(VALUE hash, const ID *names, int required, int optional, VALUE *values);

void ruby_xfree(void *pointer);
void *ruby_xrealloc(void *pointer, size_t size);
void *ruby_xmalloc(size_t size);
char *ruby_strdup(const char *string);
void *ruby_xrealloc2(void *pointer, size_t count, size_t size);
#define ALLOC_N(type, count) ((type *)ruby_xrealloc2(NULL, (count), sizeof(type)))
#define ALLOC(type) ALLOC_N(type, 1)
size_t nat_cext_allocation_size(size_t count, size_t size);
#define ALLOCA_N(type, count) ((type *)__builtin_alloca(nat_cext_allocation_size((count), sizeof(type))))
#define xrealloc ruby_xrealloc
#define xmalloc(size) ruby_xrealloc2(NULL, (size), 1)
#define xmalloc2(count, size) ruby_xrealloc2(NULL, (count), (size))
void *ruby_xcalloc(size_t count, size_t size);
#define xcalloc(count, size) ruby_xcalloc((count), (size))
#define xfree(pointer) ruby_xfree(pointer)
void *nat_c_alloc_tmp(VALUE *buffer, size_t count, size_t size);
void nat_c_free_tmp(VALUE *buffer);
#define RB_ALLOCV(buffer, count) nat_c_alloc_tmp(&(buffer), (count), 1)
#define ALLOCV(buffer, count) RB_ALLOCV(buffer, count)
#define ALLOCV_N(type, buffer, count) ((type *)nat_c_alloc_tmp(&(buffer), (count), sizeof(type)))
#define ALLOCV_END(buffer) nat_c_free_tmp(&(buffer))
#define RB_ALLOCV_N(type, buffer, count) ALLOCV_N(type, buffer, count)
#define RB_ALLOCV_END(buffer) ALLOCV_END(buffer)

VALUE rb_range_beg_len(VALUE range, long *begin, long *length, long size, int error);

#ifdef __cplusplus
}
#endif

#endif
