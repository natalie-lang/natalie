#ifndef NATALIE_CEXT_RUBY_MISSING_H
#define NATALIE_CEXT_RUBY_MISSING_H

#include <string.h>

// Like MRI, provide strlcpy to extensions on older glibc. Check the target
// headers because the installed compiler may have been built on another OS.
#ifdef __GLIBC__
#if !__GLIBC_PREREQ(2, 38)
static inline size_t strlcpy(char *dst, const char *src, size_t size) {
    size_t len = strlen(src);
    if (size > 0) {
        size_t n = len < size ? len : size - 1;
        memcpy(dst, src, n);
        dst[n] = '\0';
    }
    return len;
}
#endif
#endif

#endif
