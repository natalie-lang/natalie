#include "natalie/throw_catch_exception.hpp"
#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_catch_tags_equal(uint64_t tag, uint64_t candidate, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return Object::equal(nat_llvm_unpack(tag), nat_llvm_unpack(candidate)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_new_throw_exit(uint64_t tag, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *jump = new ThrowCatchException { nat_llvm_unpack(tag), nat_llvm_unpack(value) };
        return reinterpret_cast<uintptr_t>(jump);
    },
        native_exception, payload);
}

extern "C" uint64_t nat_rust_throw_tag(const ThrowCatchException *jump) noexcept {
    return nat_llvm_pack(jump->get_name());
}

extern "C" uint64_t nat_rust_throw_value(const ThrowCatchException *jump) noexcept {
    return nat_llvm_pack(jump->get_value().value_or(Value::nil()));
}

void ThrowCatchException::visit_children(Visitor &visitor) const {
    visitor.visit(m_name);
    if (m_value)
        visitor.visit(m_value.value());
}

}
