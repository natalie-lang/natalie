#pragma once

#include "natalie/array_storage.hpp"
#include "natalie/gc.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_trace_array_storage(const ArrayStorage *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

// Rust allocates these (nat_rust_allocate_local_variables); C++ destroys and
// traces them.
class LocalVariables : public Cell {
    friend struct ObjectLayout;

public:
    LocalVariables() = delete;

    ArrayStorage *storage() { return &m_values; }

    void visit_children(Visitor &visitor) const {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_array_storage(&m_values, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }

    String dbg_inspect(int indent = 0) const {
        return String::format("<LocalVariables {h} size={}>", this, m_values.size());
    }

private:
    ArrayStorage m_values;
};

}
