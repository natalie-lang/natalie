#include "natalie/throw_catch_exception.hpp"
#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_throw_data(void *, uint64_t tag, const uint64_t *value) noexcept;
extern "C" void nat_rust_drop_throw_data(void *) noexcept;
extern "C" uint64_t nat_rust_throw_data_tag(const void *) noexcept;
extern "C" bool nat_rust_throw_data_value(const void *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_throw_data(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

ThrowCatchException::ThrowCatchException(Value name, Optional<Value> value)
    : Cell { CellKind::ThrowCatchException } {
    const auto packed = nat_llvm_pack(value.value_or(Value::nil()));
    nat_rust_init_throw_data(m_data, nat_llvm_pack(name), value ? &packed : nullptr);
}

ThrowCatchException::~ThrowCatchException() {
    nat_rust_drop_throw_data(m_data);
}

Value ThrowCatchException::get_name() const {
    return nat_llvm_unpack(nat_rust_throw_data_tag(m_data));
}

Optional<Value> ThrowCatchException::get_value() const {
    uint64_t value;
    if (!nat_rust_throw_data_value(m_data, &value))
        return {};
    return nat_llvm_unpack(value);
}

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

extern "C" const void *nat_rust_throw_data(const ThrowCatchException *jump) noexcept {
    return jump->m_data;
}

void ThrowCatchException::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_throw_data(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

}
