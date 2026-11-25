#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rounding_mode.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_reduce_rational(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_rational_rounding(Env *, uint64_t, uint64_t, Rust::DecimalRounding, std::exception_ptr *, uint64_t *) noexcept;

RationalObject *RationalObject::create(Env *env, Integer numerator, Integer denominator) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_reduce_rational(env, nat_llvm_pack(numerator), nat_llvm_pack(denominator), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_rational();
}

// Keep these tags in sync with rational_object.rs.
enum class RationalOperation : uint8_t {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
};

extern "C" Rust::Status nat_rust_rational_arithmetic(Env *, uint64_t, uint64_t, RationalOperation, std::exception_ptr *, uint64_t *) noexcept;

extern "C" void nat_rust_init_rational(void *, uint64_t, uint64_t) noexcept;
extern "C" void nat_rust_copy_rational(void *, const void *) noexcept;
extern "C" uint64_t nat_rust_rational_components(const void *, uint64_t *) noexcept;
extern "C" bool nat_rust_rational_is_zero(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_rational(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" const void *nat_rust_rational_data(uint64_t value) noexcept {
    auto object = nat_llvm_unpack(value);
    return object.is_rational() ? object.as_rational()->m_data : nullptr;
}

RationalObject::RationalObject(Value numerator, Value denominator)
    : Object { Object::Type::Rational, GlobalEnv::the()->Object()->const_fetch("Rational"_s).as_class() } {
    assert(numerator.is_integer() && denominator.is_integer());
    nat_rust_init_rational(m_data, nat_llvm_pack(numerator), nat_llvm_pack(denominator));
    freeze();
}

RationalObject::RationalObject(const RationalObject &other)
    : Object { Object::Type::Rational, GlobalEnv::the()->Object()->const_fetch("Rational"_s).as_class() } {
    nat_rust_copy_rational(m_data, other.m_data);
    freeze();
}

bool RationalObject::is_zero() const {
    return nat_rust_rational_is_zero(m_data);
}

void RationalObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_rational(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

TM::String RationalObject::dbg_inspect(int) const {
    uint64_t denominator;
    auto numerator = nat_rust_rational_components(m_data, &denominator);
    return TM::String::format("<RationalObject {h} {}/{}>", this, nat_llvm_unpack(numerator).integer().to_string(), nat_llvm_unpack(denominator).integer().to_string());
}

extern "C" Rust::Status nat_rust_rational_coercion_error(Env *env, uint64_t value, bool inspect_literals, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        auto other = nat_llvm_unpack(value);
        auto description = inspect_literals && (other.is_nil() || other.is_true() || other.is_false() || other.is_symbol())
            ? other.inspected(env)
            : other.klass()->inspect_module();
        env->raise("TypeError", "{} can't be coerced into Rational", description);
    },
        native_exception, payload);
}

static Value rational_arithmetic(Env *env, Value self, Value other, RationalOperation operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_rational_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(other), operation, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

#define NAT_DEFINE_RATIONAL_ARITHMETIC(name, operation)                                                                                                         \
    Rust::Status RationalObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_is(env, 1);                                                                                                                        \
            return nat_rust_rational_arithmetic(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), RationalOperation::operation, native_exception, payload);     \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_RATIONAL_ARITHMETIC(add, Add)
NAT_DEFINE_RATIONAL_ARITHMETIC(sub, Subtract)
NAT_DEFINE_RATIONAL_ARITHMETIC(mul, Multiply)
NAT_DEFINE_RATIONAL_ARITHMETIC(div, Divide)
NAT_DEFINE_RATIONAL_ARITHMETIC(pow, Power)

#undef NAT_DEFINE_RATIONAL_ARITHMETIC

Value RationalObject::add(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Add);
}

Value RationalObject::sub(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Subtract);
}

Value RationalObject::mul(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Multiply);
}

Value RationalObject::div(Env *env, Value other) {
    return rational_arithmetic(env, this, other, RationalOperation::Divide);
}

extern "C" Rust::Status nat_rust_compare_rational(Env *, uint64_t, uint64_t, Rust::NumericComparison, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_coerce_rational(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_convert_complex_real_to_rational(Env *env, uint64_t real, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(KernelModule::Rational(env, nat_llvm_unpack(real), {}, true));
    },
        native_exception, payload);
}

static Value rational_compare(Env *env, Value self, Value other, Rust::NumericComparison comparison) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_compare_rational(env, nat_llvm_pack(self), nat_llvm_pack(other), comparison, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RationalObject::cmp(Env *env, Value other) {
    return rational_compare(env, this, other, Rust::NumericComparison::Order);
}

bool RationalObject::eq(Env *env, Value other) {
    return rational_compare(env, this, other, Rust::NumericComparison::Equal).is_truthy();
}

static Rust::Status rational_compare_checked(Env *env, Value self, const Args &args, Rust::NumericComparison comparison, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_compare_rational(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), comparison, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RationalObject::cmp_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return rational_compare_checked(env, self, args, Rust::NumericComparison::Order, native_exception, payload);
}

Rust::Status RationalObject::eq_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return rational_compare_checked(env, self, args, Rust::NumericComparison::Equal, native_exception, payload);
}

Rust::Status RationalObject::coerce_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_coerce_rational(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RationalObject::round_with_precision(Env *env, Value precision, Rust::DecimalRounding mode, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return nat_rust_rational_rounding(env, nat_llvm_pack(this), nat_llvm_pack(precision), mode, native_exception, payload);
}

Value RationalObject::round_to_integer(Env *env, Rust::DecimalRounding mode) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = round_with_precision(env, Value::integer(0), mode, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RationalObject::floor(Env *env) {
    return round_to_integer(env, Rust::DecimalRounding::Floor);
}

#define NAT_DEFINE_RATIONAL_ROUNDING(name, mode)                                                                                                                \
    Rust::Status RationalObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_between(env, 0, 1);                                                                                                                \
            auto precision = args.maybe_at(0).value_or(Value::integer(0));                                                                                      \
            return self.as_rational()->round_with_precision(env, precision, Rust::DecimalRounding::mode, native_exception, payload);                            \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_RATIONAL_ROUNDING(floor, Floor)
NAT_DEFINE_RATIONAL_ROUNDING(ceil, Ceil)
NAT_DEFINE_RATIONAL_ROUNDING(truncate, Truncate)

#undef NAT_DEFINE_RATIONAL_ROUNDING

Rust::Status RationalObject::round_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1, true);
        auto *half_key = "half"_s;
        args.check_keyword_args(env, {}, { half_key }, Args::KeywordRestType::None);
        auto precision = args.size(false) == 1 ? args[0] : Value::integer(0);
        auto mode = rounding_mode_from_value(env, args.keyword_arg(env, half_key));
        return self.as_rational()->round_with_precision(env, precision, mode, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RationalObject::to_i_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return self.as_rational()->round_with_precision(env, Value::integer(0), Rust::DecimalRounding::Truncate, native_exception, payload);
    },
        native_exception, payload);
}

// Keep these tags in sync with rational_object.rs.
enum class RationalUnary : uint8_t {
    Numerator,
    Denominator,
    Identity,
    Zero,
    ToFloat,
    MarshalDump,
    Inspect,
    ToString,
};

extern "C" Rust::Status nat_rust_rational_unary(Env *, uint64_t, RationalUnary, std::exception_ptr *, uint64_t *) noexcept;

#define NAT_DEFINE_RATIONAL_UNARY(name, operation)                                                                                                              \
    Rust::Status RationalObject::name##_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept { \
        return Rust::capture_status([&] {                                                                                                                       \
            args.ensure_argc_is(env, 0);                                                                                                                        \
            return nat_rust_rational_unary(env, nat_llvm_pack(self), RationalUnary::operation, native_exception, payload);                                      \
        },                                                                                                                                                      \
            native_exception, payload);                                                                                                                         \
    }

NAT_DEFINE_RATIONAL_UNARY(numerator, Numerator)
NAT_DEFINE_RATIONAL_UNARY(denominator, Denominator)
NAT_DEFINE_RATIONAL_UNARY(to_r, Identity)
NAT_DEFINE_RATIONAL_UNARY(rationalize, Identity)
NAT_DEFINE_RATIONAL_UNARY(is_zero, Zero)
NAT_DEFINE_RATIONAL_UNARY(to_f, ToFloat)
NAT_DEFINE_RATIONAL_UNARY(marshal_dump, MarshalDump)
NAT_DEFINE_RATIONAL_UNARY(inspect, Inspect)
NAT_DEFINE_RATIONAL_UNARY(to_s, ToString)

#undef NAT_DEFINE_RATIONAL_UNARY

Value RationalObject::to_f(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_rational_unary(env, nat_llvm_pack(this), RationalUnary::ToFloat, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value RationalObject::to_i(Env *env) {
    return round_to_integer(env, Rust::DecimalRounding::Truncate);
}

}
