#include "natalie/enumerator/arithmetic_sequence_object.hpp"
#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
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

Integer ArithmeticSequenceObject::calculate_step_count(Env *env) {
    auto _step = step();
    auto _begin = m_begin;
    auto _end = m_end;

    if (_end.is_nil() || _end.send(env, "infinite?"_s).is_truthy())
        return 0;

    if (_begin.send(env, "infinite?"_s).is_truthy())
        return 0;

    auto cmp = ascending(env) ? ">"_s : "<"_s;
    if (_begin.send(env, cmp, { _end }).is_truthy())
        return 0;

    if (_step.is_integer() && _begin.is_integer() && _end.is_integer()) {
        auto span = _end.integer() - _begin.integer();
        auto stride = _step.integer();
        auto count = span / stride;
        if (!exclude_end() || !(span % stride).is_zero())
            ++count;
        return count;
    }

    if (_step.is_float() || _begin.is_float() || _end.is_float()) {
        _step = _step.to_f(env);
        _begin = _begin.to_f(env);
        _end = _end.to_f(env);
    }

    if (_step.to_f(env)->is_infinity())
        return 1;

    auto n = _end.send(env, "-"_s, { _begin }).send(env, "/"_s, { _step.to_f(env) });

    // Try to fix float incorrections
    // For example: begin: 1, end: 55.6, step: 18.2
    // n = 3.0 but 1 + 3 * 18.2 = 55.599999999999994
    if (_end.send(env, cmp, { _begin.send(env, "+"_s, { n.send(env, "*"_s, { _step }) }) }).is_truthy())
        n = n.send(env, "+"_s, { Value::integer(1) });

    if (n.send(env, "=="_s, { n.send(env, "floor"_s) }).is_truthy())
        n = n.to_int(env);

    Integer step_count;
    if (n.is_integer()) {
        step_count = n.integer();

        if (!exclude_end())
            step_count += 1;
    } else {
        auto a = n.send(env, "+"_s, { n.send(env, "*"_s, { FloatObject::create(std::numeric_limits<double>::epsilon()) }) });
        auto b = a.send(env, "floor"_s).integer();
        step_count = b + 1;
    }

    return step_count;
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

bool ArithmeticSequenceObject::eq(Env *env, Value other) {
    if (!other.is_enumerator_arithmetic_sequence())
        return false;

    ArithmeticSequenceObject *other_sequence = other.as_enumerator_arithmetic_sequence();
    return Object::equal(hash(env), other_sequence->hash(env));
}

Value ArithmeticSequenceObject::hash(Env *env) {
    HashBuilder hash_builder {};
    auto hash_method = "hash"_s;

    auto add = [&hash_builder, &hash_method, env](Value value) {
        auto hash = value.send(env, hash_method);

        if (hash.is_nil())
            return;

        auto nat_int = IntegerMethods::convert_to_nat_int_t(env, hash);
        hash_builder.append(nat_int);
    };

    add(m_begin);
    add(m_end);
    add(step());

    if (m_exclude_end)
        add(Value::True());
    else
        add(Value::False());

    return Value::integer(hash_builder.digest());
}

Value ArithmeticSequenceObject::inspect(Env *env) {
    switch (m_origin) {
    case Origin::Range: {
        auto range_inspect = RangeObject::create(env, m_begin, m_end, m_exclude_end)->inspected(env);
        auto string = StringObject::format("(({}).{}", range_inspect, m_range_origin_method);

        if (has_step()) {
            string->append_char('(');
            string->append(m_step);
            string->append_char(')');
        }

        string->append_char(')');

        return string;
    }
    case Origin::Numeric: {
        auto string = StringObject::format("({}.step({}", m_begin, m_end);

        if (has_step()) {
            string->append(", ");
            string->append(m_step);
        }

        string->append("))");

        return string;
    }
    }
    return Value::nil();
}

Value ArithmeticSequenceObject::last(Env *env, Optional<Value> n) {
    auto _end = maybe_to_f(env, m_end);
    auto steps = step_count(env);

    if (n) {
        auto n_as_int = n->to_int(env);
        Integer count = n_as_int;

        if (count < 0)
            env->raise("ArgumentError", "negative array size");

        if (n_as_int > steps)
            count = steps;

        IntegerMethods::assert_fixnum(env, n_as_int);

        auto array = ArrayObject::create((size_t)count.to_nat_int_t());

        auto _begin = maybe_to_f(env, m_begin);
        auto last = _begin.send(env, "+"_s, { step().send(env, "*"_s, { steps }) });
        if (last.send(env, ">="_s, { _end }).is_truthy())
            last = last.send(env, "-"_s, { step() });

        auto begin = last.send(env, "-"_s, { step().send(env, "*"_s, { count }) });

        for (; count > 0; --count) {
            begin = begin.send(env, "+"_s, { step() });
            array->push(begin);
        }

        return array;
    } else {
        auto last = m_begin.send(env, "+"_s, { step().send(env, "*"_s, { steps - 1 }) });
        if (last.send(env, ">"_s, { m_end }).is_truthy())
            last = last.send(env, "-"_s, { step() });
        return last;
    }
}

Value ArithmeticSequenceObject::maybe_to_f(Env *env, Value v) {
    if (m_begin.is_float() || m_end.is_float())
        return v.to_f(env);
    return v;
}

Value ArithmeticSequenceObject::size(Env *env) {
    if (m_end.is_nil()) {
        if (step().send(env, "infinite?"_s).is_truthy())
            return Value::integer(1);
        return FloatObject::positive_infinity(env);
    }

    if (m_end.send(env, "infinite?"_s).is_truthy()) {
        auto cmp = ascending(env) ? ">"_s : "<"_s;
        auto same_sign = m_end.send(env, cmp, { Value::integer(0) }).is_truthy();

        if (step().send(env, "infinite?"_s).is_truthy()) {
            if (same_sign)
                return Value::integer(1);
            else
                return Value::integer(0);
        }

        if (same_sign)
            return FloatObject::positive_infinity(env);
        else
            return Value::integer(0);
    }

    return step_count(env);
}
};
