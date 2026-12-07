#ifndef NATALIE_CEXT_ENCODING_H
#define NATALIE_CEXT_ENCODING_H

#include "../ruby.h"

typedef void rb_encoding;
int rb_ascii8bit_encindex(void);
int rb_utf8_encindex(void);
int rb_usascii_encindex(void);
int rb_encoding_get(VALUE value);
rb_encoding *rb_utf8_encoding(void);
VALUE rb_enc_associate_index(VALUE value, int encoding);
int rb_enc_str_coderange(VALUE value);
VALUE rb_enc_sprintf(rb_encoding *encoding, const char *format, ...);

#define RB_ENCODING_GET(value) rb_encoding_get(value)
#define RB_ENCODING_GET_INLINED(value) rb_encoding_get(value)
#define RUBY_ENC_CODERANGE_UNKNOWN 0
#define ENC_CODERANGE_7BIT 1
#define ENC_CODERANGE_VALID 2
#define RB_ENC_CODERANGE(value) rb_enc_str_coderange(value)

#endif
