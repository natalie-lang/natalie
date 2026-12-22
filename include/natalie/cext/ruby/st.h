#ifndef NATALIE_CEXT_RUBY_ST_H
#define NATALIE_CEXT_RUBY_ST_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Use the table implementation already linked with Onigmo. */
typedef uintptr_t st_data_t;
typedef size_t st_index_t;
typedef struct st_table st_table;

enum st_retval { ST_CONTINUE,
    ST_STOP,
    ST_DELETE,
    ST_CHECK,
    ST_REPLACE };

st_table *onig_st_init_numtable(void);
st_table *onig_st_init_numtable_with_size(st_index_t size);
int onig_st_insert(st_table *table, st_data_t key, st_data_t value);
int onig_st_lookup(st_table *table, st_data_t key, st_data_t *value);
int onig_st_foreach(st_table *table, int (*function)(st_data_t, st_data_t, st_data_t), st_data_t data);
void onig_st_free_table(st_table *table);
int onig_st_locale_insensitive_strcasecmp(const char *left, const char *right);
int onig_st_locale_insensitive_strncasecmp(const char *left, const char *right, size_t length);

#define st_init_numtable onig_st_init_numtable
#define st_init_numtable_with_size onig_st_init_numtable_with_size
#define st_insert onig_st_insert
#define st_lookup onig_st_lookup
#define st_foreach onig_st_foreach
#define st_free_table onig_st_free_table
#define st_strcasecmp onig_st_locale_insensitive_strcasecmp
#define st_strncasecmp onig_st_locale_insensitive_strncasecmp

#ifdef __cplusplus
}
#endif

#endif
