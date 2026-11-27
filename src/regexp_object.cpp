#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void *nat_rust_regexp_state(uint64_t) noexcept;
extern "C" Rust::Status nat_rust_new_regexp(Env *, const StringObject *, int, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" EncodingObject *nat_rust_regexp_encoding(const void *) noexcept;

Value regexp_new(Env *env, const StringObject *pattern, int options, EncodingObject *encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_new_regexp(env, pattern, options, encoding, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

EncodingObject *regexp_encoding(Value regexp) {
    assert(regexp.is_regexp());
    return nat_rust_regexp_encoding(nat_rust_regexp_state(nat_llvm_pack(regexp)));
}

}
