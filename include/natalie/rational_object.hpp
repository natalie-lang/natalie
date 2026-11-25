#pragma once

#include "natalie/forward.hpp"
#include "natalie/object.hpp"

#include <cstddef>

namespace Natalie {

namespace Rust {
    enum class DecimalRounding : uint8_t;
}

extern "C" const void *nat_rust_rational_data(uint64_t value) noexcept;

class RationalObject : public Object {
public:
    static RationalObject *create(Value numerator, Value denominator) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RationalObject { numerator, denominator };
    }

    static RationalObject *create(const RationalObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RationalObject { other };
    }

    static RationalObject *create(Env *env, Integer numerator, Integer denominator);

    bool is_zero() const;

    Value add(Env *, Value);
    Value cmp(Env *, Value);
    Value div(Env *, Value);
    bool eq(Env *, Value);
    Value floor(Env *);
    Value mul(Env *, Value);
    Value sub(Env *, Value);
    Value to_f(Env *);
    Value to_i(Env *);
    static Rust::Status ceil_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status floor_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status round_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status add_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status div_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status mul_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status pow_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status sub_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status cmp_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status eq_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status coerce_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_i_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status truncate_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status numerator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status denominator_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_r_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status rationalize_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status is_zero_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_f_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status marshal_dump_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status inspect_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status to_s_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    virtual void visit_children(Visitor &visitor) const override;
    virtual TM::String dbg_inspect(int indent = 0) const override;

private:
    Rust::Status round_with_precision(Env *, Value precision, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;
    Value round_to_integer(Env *, Rust::DecimalRounding);

    RationalObject(Value numerator, Value denominator);
    RationalObject(const RationalObject &other);

    friend const void *nat_rust_rational_data(uint64_t value) noexcept;

    // Capacity and alignment are checked by RationalData in Rust.
    alignas(uint64_t) std::byte m_data[2 * sizeof(uint64_t)];
};

}
