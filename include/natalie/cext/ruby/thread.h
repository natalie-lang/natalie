#ifndef NATALIE_CEXT_RUBY_THREAD_H
#define NATALIE_CEXT_RUBY_THREAD_H

#include "../ruby.h"

typedef void rb_unblock_function_t(void *);
#define RUBY_UBF_IO ((rb_unblock_function_t *)-1)

void rb_thread_check_ints(void);
int ruby_thread_has_gvl_p(void);
VALUE rb_mutex_new(void);
VALUE rb_mutex_synchronize(VALUE mutex, VALUE (*function)(VALUE), VALUE argument);
void *rb_thread_call_with_gvl(void *(*function)(void *), void *argument);
void *rb_thread_call_without_gvl(void *(*function)(void *), void *argument,
    rb_unblock_function_t *unblock, void *unblock_argument);

#endif
