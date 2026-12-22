#ifndef NATALIE_CEXT_ENCODING_H
#define NATALIE_CEXT_ENCODING_H

#include "../ruby.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef void rb_encoding;
int rb_ascii8bit_encindex(void);
int rb_utf8_encindex(void);
int rb_usascii_encindex(void);
int rb_encoding_get(VALUE value);
rb_encoding *rb_utf8_encoding(void);
rb_encoding *rb_usascii_encoding(void);
rb_encoding *rb_ascii8bit_encoding(void);
rb_encoding *rb_default_external_encoding(void);
rb_encoding *rb_enc_from_index(int index);
VALUE rb_enc_from_encoding(rb_encoding *encoding);
rb_encoding *rb_find_encoding(VALUE value);
rb_encoding *rb_to_encoding(VALUE value);
int rb_enc_find_index(const char *name);
const char *rb_enc_name(rb_encoding *encoding);
int rb_enc_asciicompat(rb_encoding *encoding);
VALUE rb_enc_associate(VALUE value, rb_encoding *encoding);
rb_encoding *rb_enc_get(VALUE value);
rb_encoding *rb_default_internal_encoding(void);
rb_encoding *rb_locale_encoding(void);
rb_encoding *rb_filesystem_encoding(void);
VALUE rb_external_str_new_with_enc(const char *bytes, long length, rb_encoding *encoding);
int rb_enc_get_index(VALUE value);
int rb_to_encoding_index(VALUE value);
VALUE rb_str_export_to_enc(VALUE value, rb_encoding *encoding);
rb_encoding *rb_enc_check(VALUE left, VALUE right);
void rb_enc_copy(VALUE destination, VALUE source);
int rb_enc_mbclen(const char *start, const char *end, rb_encoding *encoding);
int rb_enc_precise_mbclen(const char *start, const char *end, rb_encoding *encoding);
int rb_enc_dummy_p(rb_encoding *encoding);
int rb_enc_mbmaxlen(rb_encoding *encoding);
const char *rb_enc_left_char_head(const char *start, const char *pointer, const char *end, rb_encoding *encoding);
#define MBCLEN_CHARFOUND_P(length) ((length) > 0)
#define MBCLEN_CHARFOUND_LEN(length) (length)
#define MBCLEN_NEEDMORE_P(length) ((length) < -1)
#define MBCLEN_NEEDMORE_LEN(length) (-1 - (length))
long rb_enc_strlen(const char *start, const char *end, rb_encoding *encoding);
long rb_memsearch(const void *needle, long needle_length, const void *haystack, long haystack_length, rb_encoding *encoding);
void rb_must_asciicompat(VALUE value);
NAT_C_NORETURN void rb_enc_raise(rb_encoding *encoding, VALUE klass, const char *format, ...);
VALUE rb_enc_associate_index(VALUE value, int encoding);
int rb_enc_str_coderange(VALUE value);
#define ENCODING_SET(value, index) rb_enc_associate_index(value, index)
#define ENC_CODERANGE_ASCIIONLY(value) (rb_enc_str_coderange(value) == ENC_CODERANGE_7BIT)
int rb_enc_str_asciicompat_p(VALUE value);
VALUE rb_enc_sprintf(rb_encoding *encoding, const char *format, ...);
VALUE rb_enc_interned_str(const char *bytes, long length, rb_encoding *encoding);
VALUE rb_enc_interned_str_cstr(const char *text, rb_encoding *encoding);
VALUE rb_enc_str_new(const char *bytes, long length, rb_encoding *encoding);
ID rb_intern3(const char *bytes, long length, rb_encoding *encoding);
VALUE rb_str_encode(VALUE value, VALUE encoding, int flags, VALUE options);
VALUE rb_enc_str_new_cstr(const char *bytes, rb_encoding *encoding);
VALUE rb_enc_str_buf_cat(VALUE string, const char *bytes, long length, rb_encoding *encoding);
VALUE rb_str_buf_cat_ascii(VALUE string, const char *bytes);
VALUE rb_str_conv_enc(VALUE string, rb_encoding *source, rb_encoding *destination);
VALUE rb_str_conv_enc_opts(VALUE string, rb_encoding *source, rb_encoding *destination, int flags, VALUE options);
int rb_enc_codelen(unsigned int codepoint, rb_encoding *encoding);
int rb_enc_mbcput(unsigned int codepoint, void *output, rb_encoding *encoding);
VALUE rb_enc_uint_chr(unsigned int codepoint, rb_encoding *encoding);
unsigned int rb_enc_codepoint_len(const char *start, const char *end, int *length, rb_encoding *encoding);
const char *rb_enc_right_char_head(const char *start, const char *pointer, const char *end, rb_encoding *encoding);

typedef struct rb_econv_t rb_econv_t;
typedef enum {
    econv_invalid_byte_sequence,
    econv_undefined_conversion,
    econv_destination_buffer_full,
    econv_source_buffer_empty,
    econv_finished,
    econv_after_output,
    econv_incomplete_input,
} rb_econv_result_t;

#define ECONV_PARTIAL_INPUT 0x20000
#define ECONV_AFTER_OUTPUT 0x40000

int rb_econv_prepare_opts(VALUE options, VALUE *converter_options);
rb_econv_t *rb_econv_open(const char *source, const char *destination, int flags);
rb_econv_t *rb_econv_open_opts(const char *source, const char *destination, int flags, VALUE options);
void rb_econv_close(rb_econv_t *converter);
rb_econv_result_t rb_econv_convert(rb_econv_t *converter, const unsigned char **source,
    const unsigned char *source_end, unsigned char **destination, unsigned char *destination_end, int flags);
VALUE rb_econv_str_convert(rb_econv_t *converter, VALUE string, int flags);
void rb_econv_check_error(rb_econv_t *converter);

#define RB_ENCODING_GET(value) rb_encoding_get(value)
#define RB_ENCODING_GET_INLINED(value) rb_encoding_get(value)
#define ENCODING_GET_INLINED(value) RB_ENCODING_GET_INLINED(value)
#define RUBY_ENC_CODERANGE_UNKNOWN 0
#define ENC_CODERANGE_7BIT 1
#define ENC_CODERANGE_VALID 2
#define RB_ENC_CODERANGE(value) rb_enc_str_coderange(value)

#ifdef __cplusplus
}
#endif

#endif
