#ifndef NATALIE_CEXT_RUBY_IO_H
#define NATALIE_CEXT_RUBY_IO_H

#include "../ruby.h"
#include "encoding.h"

#define FMODE_READABLE 1
#define FMODE_WRITABLE 2
#define FMODE_READWRITE (FMODE_READABLE | FMODE_WRITABLE)
#define FMODE_APPEND 4
#define FMODE_TRUNC 8
#define FMODE_SETENC_BY_BOM 16

typedef struct {
    rb_encoding *enc;
    rb_encoding *enc2;
} rb_io_enc_t;

void rb_io_extract_modeenc(VALUE *mode, const VALUE *permission, VALUE options, int *oflags, int *fmode, rb_io_enc_t *encoding);
VALUE rb_io_puts(int argc, const VALUE *argv, VALUE io);
VALUE rb_io_print(int argc, const VALUE *argv, VALUE io);
VALUE rb_io_printf(int argc, const VALUE *argv, VALUE io);
VALUE rb_io_addstr(VALUE io, VALUE value);
VALUE nat_c_record_separator(void);
#define rb_rs nat_c_record_separator()
static inline VALUE rb_io_taint_check(VALUE io) {
    rb_check_frozen(io);
    return io;
}

int rb_io_descriptor(VALUE io);
int rb_io_extract_encoding_option(VALUE options, rb_encoding **encoding, rb_encoding **external, int *mode);
VALUE rb_file_open_str(VALUE path, const char *mode);
VALUE rb_io_close(VALUE io);

#endif
