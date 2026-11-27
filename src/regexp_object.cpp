#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" regex_t *nat_rust_regexp_compiled(const void *) noexcept;
extern "C" const StringObject *nat_rust_regexp_pattern(const void *) noexcept;

extern "C" void *nat_rust_regexp_state(uint64_t) noexcept;
extern "C" Rust::Status nat_rust_construct_regexp(uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_new_regexp(Env *, const StringObject *, int, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" EncodingObject *nat_rust_regexp_encoding(const void *) noexcept;

static void *state_of(Value regexp) {
    assert(regexp.is_regexp());
    return nat_rust_regexp_state(nat_llvm_pack(regexp));
}

Value regexp_new(Env *env, const StringObject *pattern, int options, EncodingObject *encoding) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_new_regexp(env, pattern, options, encoding, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value regexp_new(Env *env, const String &pattern, int options, EncodingObject *encoding) {
    auto *snapshot = StringObject::create(pattern);
    snapshot->freeze();
    return regexp_new(env, snapshot, options, encoding);
}

Value regexp_compile(Env *env, ClassObject *klass, Value pattern, Optional<Value> flags) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_construct_regexp(klass ? nat_llvm_pack(klass) : 0, &native_exception, &payload);
    auto regexp = nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
    if (flags)
        regexp.send(env, "initialize"_s, { pattern, flags.value() });
    else
        regexp.send(env, "initialize"_s, { pattern });
    return regexp;
}

regex_t *regexp_compiled(Value regexp) {
    return nat_rust_regexp_compiled(state_of(regexp));
}

const StringObject *regexp_pattern(Value regexp) {
    return nat_rust_regexp_pattern(state_of(regexp));
}

EncodingObject *regexp_encoding(Value regexp) {
    return nat_rust_regexp_encoding(state_of(regexp));
}

void regexp_assert_initialized(Env *env, Value regexp) {
    if (!regexp_compiled(regexp))
        env->raise("TypeError", "uninitialized Regexp");
}

extern "C" OnigEncoding nat_rust_onig_encoding(const EncodingObject *) noexcept;

OnigEncoding ruby_encoding_to_onig_encoding(NonNullPtr<const EncodingObject> encoding) {
    return nat_rust_onig_encoding(encoding.operator->());
}

extern "C" Rust::Status nat_rust_regexp_quote(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Value regexp_quote(Env *env, Value string) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_quote(env, nat_llvm_pack(string), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

// Keep these tags in sync with regexp_object.rs.
extern "C" Rust::Status nat_rust_regexp_match_at_byte_offset(Env *, Env *, uint64_t, StringObject *, size_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_new_match_data(OnigRegion *, StringObject *, Object *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_regexp_captures(Env *, const void *, const void *, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" bool nat_rust_regexp_equal(const void *, const void *, const void *, const void *) noexcept;
extern "C" Rust::Status nat_rust_regexp_hash(Env *, const void *, std::exception_ptr *, uint64_t *) noexcept;

Value regexp_names(Env *env, Value regexp) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_regexp_captures(env, regexp.object(), state_of(regexp), false, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool regexp_equal(Value left, Value right) {
    return nat_rust_regexp_equal(left.object(), state_of(left), right.object(), state_of(right));
}

Value regexp_hash(Env *env, Value regexp) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    const auto status = nat_rust_regexp_hash(env, state_of(regexp), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
