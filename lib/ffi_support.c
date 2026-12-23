// libffi call preparation for lib/ffi.rs, which identifies types by the
// codes in its `TYPE_*` constants.

#include <ffi.h>
#include <stdlib.h>

#ifndef __APPLE__
#include <gnu/lib-names.h>
#endif

typedef struct {
    ffi_cif cif;
    ffi_type **types;
} nat_ffi_function;

static ffi_type *ffi_type_for(int code) {
    switch (code) {
    case 0:
        return &ffi_type_void;
    case 1:
        return &ffi_type_ushort;
    case 2:
        return &ffi_type_uchar;
    case 3:
        return &ffi_type_double;
    case 4:
        return &ffi_type_sint;
    case 5:
        return &ffi_type_uint;
    case 6:
        return &ffi_type_ulong;
    case 7:
    case 9:
        return &ffi_type_uint64;
    case 10:
        return &ffi_type_sint64;
    case 12:
        return &ffi_type_sint32;
    case 14:
        return &ffi_type_sint8;
    case 15:
        return &ffi_type_uint32;
    default:
        return &ffi_type_pointer;
    }
}

// Returns the prepared call, or NULL with libffi's status in `status`.
void *nat_ffi_prepare(size_t count, const int *codes, int return_code, int *status) {
    nat_ffi_function *function = calloc(1, sizeof(nat_ffi_function));
    if (!function) {
        *status = FFI_BAD_TYPEDEF;
        return NULL;
    }
    function->types = calloc(count ? count : 1, sizeof(ffi_type *));
    if (!function->types) {
        free(function);
        *status = FFI_BAD_TYPEDEF;
        return NULL;
    }
    for (size_t i = 0; i < count; i++)
        function->types[i] = ffi_type_for(codes[i]);
    *status = ffi_prep_cif(&function->cif, FFI_DEFAULT_ABI, (unsigned int)count, ffi_type_for(return_code), function->types);
    if (*status != FFI_OK) {
        free(function->types);
        free(function);
        return NULL;
    }
    return function;
}

void nat_ffi_call(void *prepared, void *fn, void *result, void **values) {
    nat_ffi_function *function = prepared;
    ffi_call(&function->cif, FFI_FN(fn), result, values);
}

void nat_ffi_release(void *prepared) {
    nat_ffi_function *function = prepared;
    free(function->types);
    free(function);
}

const char *nat_ffi_libc_name(void) {
#ifdef __APPLE__
    return "libc.dylib";
#else
    return LIBC_SO;
#endif
}
