#include "natalie/enumerator/arithmetic_sequence_object.hpp"
#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Enumerator {
ArithmeticSequenceObject::ArithmeticSequenceObject(Env *env, Origin origin, const TM::String &range_origin_method, Value begin, Value end, Value step, bool exclude_end)
    : Object { Object::Type::EnumeratorArithmeticSequence, fetch_nested_const({ "Enumerator"_s, "ArithmeticSequence"_s }).as_class() }
    , m_origin { origin }
    , m_range_origin_method { range_origin_method }
    , m_begin { begin }
    , m_end { end }
    , m_step { step }
    , m_exclude_end { exclude_end } {
    auto Enumerator = GlobalEnv::the()->Object()->const_fetch("Enumerator"_s).as_module();
    auto method_info = Enumerator->find_method(env, "initialize"_s);
    method_info.method()->call(env, this, {}, Block::create(*env, this, enum_block, 1));
}

ArithmeticSequenceObject::ArithmeticSequenceObject(Env *env, Origin origin, Value begin, Value end, Value step, bool exclude_end)
    : ArithmeticSequenceObject(env, origin, {}, begin, end, step, exclude_end) { }

bool ArithmeticSequenceObject::calculate_ascending(Env *env) {
    return step().send(env, ">"_s, { Value::integer(0) }).is_truthy();
}

extern "C" Rust::Status nat_rust_calculate_progression_count(Env *, ArithmeticSequenceObject *, uint64_t, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_arithmetic_sequence_size(Env *, ArithmeticSequenceObject *, uint64_t, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Integer ArithmeticSequenceObject::calculate_step_count(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_calculate_progression_count(env, this, nat_llvm_pack(m_begin), nat_llvm_pack(m_end), nat_llvm_pack(step()), m_exclude_end, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).integer();
}

extern "C" Rust::Status nat_rust_progression_cached(Env *env, ArithmeticSequenceObject *sequence, bool direction, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (direction)
            return nat_llvm_pack(sequence->ascending(env) ? Value::True() : Value::False());
        return nat_llvm_pack(sequence->step_count(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_progression_double(Env *env, uint64_t input, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(input).to_f(env)->to_double();
        uint64_t bits;
        static_assert(sizeof(bits) == sizeof(value));
        memcpy(&bits, &value, sizeof(bits));
        return bits;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_progression_box(Env *env, double input, bool integer, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (!integer && input == std::numeric_limits<double>::infinity())
            return nat_llvm_pack(FloatObject::positive_infinity(env));
        Value value = FloatObject::create(input);
        return integer ? nat_llvm_pack(value.to_int(env)) : nat_llvm_pack(value);
    },
        native_exception, payload);
}

struct ArithmeticProgression {
    uint64_t begin;
    uint64_t end;
    uint64_t step;
    uint64_t count;
    bool ascending;
};

enum class ProgressionOperation : uint8_t {
    Add,
    Multiply,
    Greater,
    Less,
    Infinite,
    Float,
    Yield,
    Subtract,
    Divide,
    Floor,
    ToInteger,
    IntegerDifference,
    IntegerQuotient,
    IntegerRemainder,
};

extern "C" Rust::Status nat_rust_iterate_arithmetic_sequence(Env *, const ArithmeticProgression *, Block *, uint64_t yielder, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_progression_operation(Env *env, uint64_t receiver, uint64_t argument, ProgressionOperation operation, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto value = nat_llvm_unpack(receiver);
        auto arg = nat_llvm_unpack(argument);
        switch (operation) {
        case ProgressionOperation::Add:
            return nat_llvm_pack(value.send(env, "+"_s, { arg }));
        case ProgressionOperation::Multiply:
            return nat_llvm_pack(value.send(env, "*"_s, { arg }));
        case ProgressionOperation::Greater:
            return nat_llvm_pack(value.send(env, ">"_s, { arg }));
        case ProgressionOperation::Less:
            return nat_llvm_pack(value.send(env, "<"_s, { arg }));
        case ProgressionOperation::Infinite:
            return nat_llvm_pack(value.send(env, "infinite?"_s));
        case ProgressionOperation::Float:
            return nat_llvm_pack(value.to_f(env));
        case ProgressionOperation::Yield:
            return nat_llvm_pack(value.send(env, "<<"_s, { arg }));
        case ProgressionOperation::Subtract:
            return nat_llvm_pack(value.send(env, "-"_s, { arg }));
        case ProgressionOperation::Divide:
            return nat_llvm_pack(value.send(env, "/"_s, { arg }));
        case ProgressionOperation::Floor:
            return nat_llvm_pack(value.send(env, "floor"_s));
        case ProgressionOperation::ToInteger:
            return nat_llvm_pack(value.to_int(env));
        case ProgressionOperation::IntegerDifference:
            return nat_llvm_pack(value.integer() - arg.integer());
        case ProgressionOperation::IntegerQuotient:
            return nat_llvm_pack(value.integer() / arg.integer());
        case ProgressionOperation::IntegerRemainder:
            return nat_llvm_pack(value.integer() % arg.integer());
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

Rust::Status ArithmeticSequenceObject::iterate_checked(Env *env, Block *block, Value yielder, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto count = step_count(env);
        ArithmeticProgression progression {
            nat_llvm_pack(m_begin), nat_llvm_pack(m_end), nat_llvm_pack(step()), nat_llvm_pack(count), ascending(env)
        };
        auto status = nat_rust_iterate_arithmetic_sequence(env, &progression, block, nat_llvm_pack(yielder), native_exception, payload);
        if (status == Rust::Status::Ok)
            *payload = nat_llvm_pack(this);
        return status;
    },
        native_exception, payload);
}

Rust::Status ArithmeticSequenceObject::each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        if (!block) {
            *payload = nat_llvm_pack(self);
            return Rust::Status::Ok;
        }
        return self.as_enumerator_arithmetic_sequence()->iterate_checked(env, block, Value::nil(), native_exception, payload);
    },
        native_exception, payload);
}

Value ArithmeticSequenceObject::enum_block(Env *env, Value self, Args &&args, Block *) {
    auto yielder = args.at(0);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = self.as_enumerator_arithmetic_sequence()->iterate_checked(env, nullptr, yielder, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

struct ProgressionIdentity {
    uint64_t begin;
    uint64_t end;
    uint64_t step;
    bool exclusive;
};

extern "C" void nat_rust_progression_identity(uint64_t value, ProgressionIdentity *identity) noexcept {
    auto *sequence = nat_llvm_unpack(value).as_enumerator_arithmetic_sequence();
    *identity = { nat_llvm_pack(sequence->begin()), nat_llvm_pack(sequence->end()), nat_llvm_pack(sequence->step()), sequence->exclude_end() };
}

extern "C" Rust::Status nat_rust_arithmetic_sequence_equal(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_arithmetic_sequence_hash(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ArithmeticSequenceObject::eq_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_arithmetic_sequence_equal(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ArithmeticSequenceObject::hash_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_arithmetic_sequence_hash(env, nat_llvm_pack(self), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_arithmetic_sequence_inspect(Env *, uint64_t, uint64_t, uint64_t, uint64_t, bool, uint64_t range_method, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ArithmeticSequenceObject::inspect_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *sequence = self.as_enumerator_arithmetic_sequence();
        Value method = Value::nil();
        if (sequence->m_origin == Origin::Range)
            method = StringObject::create(sequence->m_range_origin_method);
        return nat_rust_arithmetic_sequence_inspect(env, nat_llvm_pack(self), nat_llvm_pack(sequence->m_begin), nat_llvm_pack(sequence->m_end), nat_llvm_pack(sequence->m_step), sequence->m_exclude_end, nat_llvm_pack(method), FiberObject::current()->recursion_slot(), native_exception, payload);
    },
        native_exception, payload);
}

enum class ProgressionLastError : uint8_t {
    Endless,
    NegativeCount,
    CountTooLarge,
};

extern "C" Rust::Status nat_rust_progression_last_error(Env *env, ProgressionLastError error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case ProgressionLastError::Endless:
            env->raise("RangeError", "cannot get the last element of endless arithmetic sequence");
        case ProgressionLastError::NegativeCount:
            env->raise("ArgumentError", "negative array size");
        case ProgressionLastError::CountTooLarge:
            env->raise("RangeError", "bignum too big to convert into 'long'");
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_arithmetic_sequence_last(Env *, ArithmeticSequenceObject *, uint64_t, uint64_t, uint64_t, bool, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status ArithmeticSequenceObject::last_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto *sequence = self.as_enumerator_arithmetic_sequence();
        auto requested = args.maybe_at(0);
        return nat_rust_arithmetic_sequence_last(env, sequence, nat_llvm_pack(sequence->m_begin), nat_llvm_pack(sequence->m_end), nat_llvm_pack(sequence->step()), sequence->m_exclude_end, nat_llvm_pack(requested.value_or(Value::nil())), requested.has_value(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ArithmeticSequenceObject::size_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *sequence = self.as_enumerator_arithmetic_sequence();
        return nat_rust_arithmetic_sequence_size(env, sequence, nat_llvm_pack(sequence->m_begin), nat_llvm_pack(sequence->m_end), nat_llvm_pack(sequence->step()), native_exception, payload);
    },
        native_exception, payload);
}
};
