#ifndef NATALIE_CEXT_ENCODING_H
#define NATALIE_CEXT_ENCODING_H

#include "../ruby.h"

typedef void rb_encoding;
int rb_ascii8bit_encindex(void);
int rb_utf8_encindex(void);
int rb_usascii_encindex(void);
int rb_encoding_get(VALUE value);
rb_encoding *rb_utf8_encoding(void);
rb_encoding *rb_enc_get(VALUE value);
rb_encoding *rb_enc_check(VALUE left, VALUE right);
void rb_enc_copy(VALUE destination, VALUE source);
int rb_enc_mbclen(const char *start, const char *end, rb_encoding *encoding);
long rb_enc_strlen(const char *start, const char *end, rb_encoding *encoding);
long rb_memsearch(const void *needle, long needle_length, const void *haystack, long haystack_length, rb_encoding *encoding);
void rb_must_asciicompat(VALUE value);
_Noreturn void rb_enc_raise(rb_encoding *encoding, VALUE klass, const char *format, ...);
VALUE rb_enc_associate_index(VALUE value, int encoding);
int rb_enc_str_coderange(VALUE value);
VALUE rb_enc_sprintf(rb_encoding *encoding, const char *format, ...);

#define RB_ENCODING_GET(value) rb_encoding_get(value)
#define RB_ENCODING_GET_INLINED(value) rb_encoding_get(value)
#define ENCODING_GET_INLINED(value) RB_ENCODING_GET_INLINED(value)
#define RUBY_ENC_CODERANGE_UNKNOWN 0
#define ENC_CODERANGE_7BIT 1
#define ENC_CODERANGE_VALID 2
#define RB_ENC_CODERANGE(value) rb_enc_str_coderange(value)

#endif
