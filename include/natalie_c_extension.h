#ifndef NATALIE_C_EXTENSION_H
#define NATALIE_C_EXTENSION_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
#define NAT_C_NORETURN [[noreturn]]
extern "C" {
#else
#define NAT_C_NORETURN _Noreturn
#endif

typedef uint64_t NatCValue;
typedef void (*NatCInitializer)(void);
typedef NatCValue (*NatCProtected)(NatCValue);
typedef uint32_t (*NatCFileBody)(void *, NatCValue, void *, void *, NatCValue *);

typedef struct {
    const char *feature;
    const char *path;
    NatCFileBody body;
} NatCRequire;

uint32_t nat_c_extension_load(void *env, NatCInitializer init, const NatCRequire *requires,
    size_t require_count, NatCValue *payload);
uint32_t nat_c_extension_invoke(void *env, void *function, int arity, NatCValue self,
    size_t argc, const NatCValue *argv, bool keywords, NatCValue *payload);
void *nat_c_extension_env(void);
NatCValue nat_c_extension_outcome(uint32_t status, NatCValue payload);
NatCValue nat_c_extension_protect(NatCProtected callback, NatCValue argument, int *state);
NAT_C_NORETURN void nat_c_extension_jump(int status, NatCValue payload);
NatCValue nat_c_extension_error(void);
void nat_c_extension_set_error(NatCValue payload);

#ifdef __cplusplus
}
#endif

#endif
