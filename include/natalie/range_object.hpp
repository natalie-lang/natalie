#pragma once

#include <cstddef>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

extern "C" const void *nat_rust_range_bounds(uint64_t) noexcept;

class RangeObject : public Object {
public:
    static RangeObject *create() {
        return new RangeObject();
    }

    static RangeObject *create(ClassObject *klass) {
        return new RangeObject(klass);
    }

    static RangeObject *create(const RangeObject &other) {
        return new RangeObject(other);
    }

    static RangeObject *create(Env *, Value, Value, bool);

    Value begin() const;
    Value end() const;
    bool exclude_end() const;

    Value to_a(Env *);
    String to_s() const;

    static Value size_fn(Env *env, Value self, Args &&, Block *) {
        return Value::integer(self.as_range()->to_a(env).as_array()->size());
    }

    virtual void visit_children(Visitor &visitor) const override;

    virtual String dbg_inspect(int indent = 0) const override;

private:
    friend const void *nat_rust_range_bounds(uint64_t) noexcept;
    RangeObject();
    RangeObject(ClassObject *);
    RangeObject(const RangeObject &);
    RangeObject(Value begin, Value end, bool exclude_end);

    // Rust RangeBounds. Keep its size and alignment assertions in range_object.rs.
    alignas(8) std::byte m_bounds[24];
};

}
