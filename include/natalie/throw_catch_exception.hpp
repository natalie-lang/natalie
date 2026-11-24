#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"
#include <cstddef>

namespace Natalie {

class ThrowCatchException;
extern "C" const void *nat_rust_throw_data(const ThrowCatchException *) noexcept;

class ThrowCatchException : public Cell {
public:
    ThrowCatchException(Value name, Optional<Value> value = {});
    ~ThrowCatchException() override;

    ThrowCatchException(const ThrowCatchException &) = delete;
    ThrowCatchException &operator=(const ThrowCatchException &) = delete;

    Value get_name() const;
    Optional<Value> get_value() const;

    virtual void visit_children(Visitor &visitor) const override;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<ThrowCatchException {h}>", this);
    }

private:
    friend const void *nat_rust_throw_data(const ThrowCatchException *) noexcept;

    // Capacity and alignment are checked by ThrowData in Rust.
    alignas(8) std::byte m_data[24];
};

}
