#pragma once

#include "natalie/forward.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

#include <cstddef>

namespace Natalie {

extern "C" const void *nat_rust_complex_data(uint64_t value) noexcept;

class ComplexObject : public Object {
public:
    static ComplexObject *create();
    static ComplexObject *create(ClassObject *klass);
    static ComplexObject *create(Value real);
    static ComplexObject *create(Value real, Value imaginary);
    static ComplexObject *create(const ComplexObject &other);

    static Rust::Status imaginary_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status real_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    virtual void visit_children(Visitor &visitor) const override;

private:
    ComplexObject(ClassObject *klass, Value real, Value imaginary);
    ComplexObject(const ComplexObject &other);

    friend const void *nat_rust_complex_data(uint64_t value) noexcept;

    // Capacity and alignment are checked by ComplexData in Rust.
    alignas(uint64_t) std::byte m_data[2 * sizeof(uint64_t)];
};

}
