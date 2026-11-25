#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_complex(void *, uint64_t, uint64_t) noexcept;
extern "C" void nat_rust_copy_complex(void *, const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_complex(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_complex_component(uint64_t, bool, uint64_t *) noexcept;

extern "C" const void *nat_rust_complex_data(uint64_t value) noexcept {
    auto object = nat_llvm_unpack(value);
    return object.is_complex() ? object.as_complex()->m_data : nullptr;
}

static ClassObject *complex_class() {
    return GlobalEnv::the()->Object()->const_fetch("Complex"_s).as_class();
}

ComplexObject *ComplexObject::create() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return new ComplexObject { complex_class(), Value::nil(), Value::nil() };
}

ComplexObject *ComplexObject::create(ClassObject *klass) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return new ComplexObject { klass, Value::nil(), Value::nil() };
}

ComplexObject *ComplexObject::create(Value real) {
    return create(real, Value::integer(0));
}

ComplexObject *ComplexObject::create(Value real, Value imaginary) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return new ComplexObject { complex_class(), real, imaginary };
}

ComplexObject *ComplexObject::create(const ComplexObject &other) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return new ComplexObject { other };
}

ComplexObject::ComplexObject(ClassObject *klass, Value real, Value imaginary)
    : Object { Object::Type::Complex, klass } {
    nat_rust_init_complex(m_data, nat_llvm_pack(real), nat_llvm_pack(imaginary));
    freeze();
}

ComplexObject::ComplexObject(const ComplexObject &other)
    : Object { other } {
    nat_rust_copy_complex(m_data, other.m_data);
    freeze();
}

void ComplexObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_complex(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

static Rust::Status complex_component_checked(Env *env, Value self, const Args &args, bool imaginary, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_complex_component(nat_llvm_pack(self), imaginary, payload);
    },
        native_exception, payload);
}

Rust::Status ComplexObject::imaginary_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return complex_component_checked(env, self, args, true, native_exception, payload);
}

Rust::Status ComplexObject::real_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return complex_component_checked(env, self, args, false, native_exception, payload);
}

}
