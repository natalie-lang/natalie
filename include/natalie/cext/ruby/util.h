#ifndef NATALIE_CEXT_RUBY_UTIL_H
#define NATALIE_CEXT_RUBY_UTIL_H

#include <stddef.h>
#include <sys/types.h>

#define DECIMAL_SIZE_OF_BITS(bits) (((bits) * 30103) / 100000 + 1)

unsigned long ruby_scan_digits(const char *text, ssize_t length, int base, size_t *consumed, int *overflow);

#endif
