#ifndef NATALIE_CEXT_RUBY_RE_H
#define NATALIE_CEXT_RUBY_RE_H

#include "../ruby.h"
// Natalie builds standalone Onigmo with capture history, which adds a
// field to OnigRegion. Extensions that embed a region need the same layout.
#define USE_CAPTURE_HISTORY
#include <onigmo.h>

typedef OnigPosition (*NatCRegexpMatch)(regex_t *, VALUE, OnigRegion *, void *);
OnigPosition rb_reg_onig_match(VALUE regexp, VALUE string, NatCRegexpMatch match, void *args, OnigRegion *region);
int rb_reg_region_copy(OnigRegion *to, const OnigRegion *from);
regex_t *nat_c_regexp_ptr(VALUE regexp);
VALUE rb_reg_new(const char *pattern, long length, int options);
VALUE rb_reg_nth_match(int index, VALUE match);
VALUE rb_backref_get(void);
void rb_backref_set(VALUE match);
// Natalie does not reuse MatchData objects between matches.
static inline void rb_match_busy(VALUE match) { (void)match; }
#define RREGEXP_PTR(value) nat_c_regexp_ptr(value)

#endif
