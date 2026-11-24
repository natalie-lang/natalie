#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_array_drop_while(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;

extern "C" bool nat_rust_array_get(ArrayObject *array, size_t index, uint64_t *value) noexcept {
    if (index >= array->size())
        return false;
    *value = nat_llvm_pack(array->at(index));
    return true;
}

Value ArrayObject::drop_while(Env *env, Block *block) {
    if (!block)
        return send(env, "enum_for"_s, { "drop_while"_s });

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_drop_while(env, block, &native_exception, this, &payload);
    auto offset = Rust::unwrap(status, payload, native_exception);
    return ArrayObject::create(m_vector.slice(offset, 0));
}

}
