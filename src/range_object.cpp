#include "natalie.hpp"
#include "natalie/bsearch.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

RangeObject *RangeObject::create(Env *env, Value begin, Value end, bool exclude_end) {
    assert_no_bad_value(env, begin, end);
    auto range = new RangeObject(begin, end, exclude_end);
    range->freeze();
    return range;
}

void RangeObject::assert_no_bad_value(Env *env, Value begin, Value end) {
    if (!begin.is_nil() && !end.is_nil() && begin.send(env, "<=>"_s, { end }).is_nil())
        env->raise("ArgumentError", "bad value for range");
}

Value RangeObject::initialize(Env *env, Value begin, Value end, Optional<Value> exclude_end_value) {
    assert_not_frozen(env);

    assert_no_bad_value(env, begin, end);

    m_begin = begin;
    m_end = end;
    m_exclude_end = exclude_end_value && exclude_end_value->is_truthy();
    freeze();

    return this;
}

extern "C" Rust::Status nat_rust_range_integer_order(uint64_t left, uint64_t right, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&]() -> int64_t {
        auto lhs = nat_llvm_unpack(left).integer();
        auto rhs = nat_llvm_unpack(right).integer();
        return lhs < rhs ? -1 : (lhs == rhs ? 0 : 1);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_next_integer(uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).integer() + Integer(1));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_check_successor(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto item = nat_llvm_unpack(value);
        if (!item.respond_to(env, "succ"_s))
            env->raise("TypeError", "can't iterate from {}", item.klass()->inspect_module());
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_successor(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).send(env, "succ"_s));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_symbol_to_string(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).as_symbol()->to_s(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_string_to_symbol(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).as_string()->to_symbol(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_to_a(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_range_each(Env *, uint64_t, uint64_t, uint64_t, bool, Block *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_range_first(Env *, uint64_t, uint64_t, bool, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_range_include(Env *, uint64_t, uint64_t, uint64_t, bool, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

enum class RangeErrorKind : uint8_t {
    EndlessArray,
    BeginlessFirst,
    NegativeCount,
    UnboundedInclude,
    ZeroStep,
    NegativeStep,
};

extern "C" Rust::Status nat_rust_range_error(Env *env, RangeErrorKind error, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        switch (error) {
        case RangeErrorKind::EndlessArray:
            env->raise("RangeError", "cannot convert endless range to an array");
        case RangeErrorKind::BeginlessFirst:
            env->raise("RangeError", "cannot get the first element of beginless range");
        case RangeErrorKind::NegativeCount:
            env->raise("ArgumentError", "negative array size (or size too big)");
        case RangeErrorKind::UnboundedInclude:
            env->raise("TypeError", "cannot determine inclusion in beginless/endless ranges");
        case RangeErrorKind::ZeroStep:
            env->raise("ArgumentError", "step can't be 0");
        case RangeErrorKind::NegativeStep:
            env->raise("ArgumentError", "step can't be negative");
        }
        TM_UNREACHABLE();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_each_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        auto *size_block = Block::create(*env, self, RangeObject::size_fn, 0);
        return nat_llvm_pack(self.send(env, "enum_for"_s, { "each"_s }, size_block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_cover(Env *env, uint64_t receiver, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(receiver).send(env, "cover?"_s, { nat_llvm_unpack(argument) }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_is_numeric(Env *env, uint64_t argument, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto numeric = GlobalEnv::the()->Object()->const_fetch("Numeric"_s);
        return nat_llvm_pack(nat_llvm_unpack(argument).is_a(env, numeric) ? Value::True() : Value::False());
    },
        native_exception, payload);
}

Value RangeObject::to_a(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_range_to_a(env, nat_llvm_pack(m_begin), nat_llvm_pack(m_end), m_exclude_end, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status RangeObject::to_a_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *range = self.as_range();
        return nat_rust_range_to_a(env, nat_llvm_pack(range->m_begin), nat_llvm_pack(range->m_end), range->m_exclude_end, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *range = self.as_range();
        return nat_rust_range_each(env, nat_llvm_pack(self), nat_llvm_pack(range->m_begin), nat_llvm_pack(range->m_end), range->m_exclude_end, block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::first_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto *range = self.as_range();
        auto count = args.maybe_at(0);
        return nat_rust_range_first(env, nat_llvm_pack(range->m_begin), nat_llvm_pack(range->m_end), range->m_exclude_end, nat_llvm_pack(count.value_or(Value::nil())), count.has_value(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::include_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        auto *range = self.as_range();
        return nat_rust_range_include(env, nat_llvm_pack(self), nat_llvm_pack(range->m_begin), nat_llvm_pack(range->m_end), range->m_exclude_end, nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

Value RangeObject::inspect(Env *env) {
    if (m_exclude_end) {
        if (m_end.is_nil()) {
            if (m_begin.is_nil()) {
                return StringObject::create("nil...nil");
            } else {
                return StringObject::format("{}...", m_begin.inspected(env));
            }
        } else {
            if (m_begin.is_nil()) {
                return StringObject::format("...{}", m_end.inspected(env));
            } else {
                return StringObject::format("{}...{}", m_begin.inspected(env), m_end.inspected(env));
            }
        }
    } else {
        if (m_end.is_nil()) {
            if (m_begin.is_nil()) {
                return StringObject::create("nil..nil");
            } else {
                return StringObject::format("{}..", m_begin.inspected(env));
            }
        } else {
            if (m_begin.is_nil()) {
                return StringObject::format("..{}", m_end.inspected(env));
            } else {
                return StringObject::format("{}..{}", m_begin.inspected(env), m_end.inspected(env));
            }
        }
    }
}

Value RangeObject::last(Env *env, Optional<Value> n) {
    if (m_end.is_nil())
        env->raise("RangeError", "cannot get the last element of endless range");

    if (!n)
        return end();

    return to_a(env).as_array()->last(env, n);
}

String RangeObject::dbg_inspect(int indent) const {
    auto dots = m_exclude_end ? "..." : "..";
    return String::format("<RangeObject {h} {}{}{}>", this, m_begin.dbg_inspect(indent), dots, m_end.dbg_inspect());
}

Value RangeObject::to_s(Env *env) {
    auto begin = m_begin.send(env, "to_s"_s).as_string();
    auto end = m_end.send(env, "to_s"_s).as_string();
    return StringObject::format(m_exclude_end ? "{}...{}" : "{}..{}", begin, end);
}

bool RangeObject::eq(Env *env, Value other_value) {
    if (other_value.is_range()) {
        RangeObject *other = other_value.as_range();
        Value begin = other->begin();
        Value end = other->end();
        bool begin_equal = m_begin.send(env, "=="_s, { begin }).is_truthy();
        bool end_equal = m_end.send(env, "=="_s, { end }).is_truthy();
        if (begin_equal && end_equal && m_exclude_end == other->m_exclude_end) {
            return true;
        }
    }
    return false;
}

bool RangeObject::eql(Env *env, Value other_value) {
    if (other_value.is_range()) {
        RangeObject *other = other_value.as_range();
        Value begin = other->begin();
        Value end = other->end();
        bool begin_equal = m_begin.send(env, "eql?"_s, { begin }).is_truthy();
        bool end_equal = m_end.send(env, "eql?"_s, { end }).is_truthy();
        if (begin_equal && end_equal && m_exclude_end == other->m_exclude_end) {
            return true;
        }
    }
    return false;
}

Value RangeObject::bsearch(Env *env, Block *block) {
    if ((!m_begin.is_numeric() && !m_begin.is_nil()) || (!m_end.is_numeric() && !m_end.is_nil()) || (m_begin.is_nil() && m_end.is_nil()))
        env->raise("TypeError", "can't do binary search for {}", m_begin.klass()->inspect_module());

    if (!block)
        return enum_for(env, "bsearch");

    if (!m_begin.is_float() && !m_end.is_float())
        return binary_search_integer(env, m_begin, m_end, block, m_exclude_end);

    double left = m_begin.is_nil() ? -std::numeric_limits<double>::infinity() : m_begin.to_f(env)->to_double();
    double right = m_end.is_nil() ? std::numeric_limits<double>::infinity() : m_end.to_f(env)->to_double();
    return binary_search_float(env, left, right, block, m_exclude_end);
}

extern "C" Rust::Status nat_rust_range_step(Env *, uint64_t, uint64_t, uint64_t, bool, uint64_t, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status RangeObject::step_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto *range = self.as_range();
        return nat_rust_range_step(env, nat_llvm_pack(self), nat_llvm_pack(range->m_begin), nat_llvm_pack(range->m_end), range->m_exclude_end, nat_llvm_pack(args.maybe_at(0).value_or(Value::nil())), block, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_coerce_step(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto step = nat_llvm_unpack(value);
        auto coerce = "coerce"_s;
        if (!step.respond_to(env, coerce))
            env->raise("TypeError", "no implicit conversion of {} into Integer", step.klass()->inspect_module());
        return nat_llvm_pack(step.send(env, coerce, { Value::integer(0) }).as_array_or_raise(env)->last());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_make_sequence(Env *env, uint64_t begin, uint64_t end, uint64_t step, bool exclusive, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Enumerator::ArithmeticSequenceObject::from_range(env, env->current_method()->name(), nat_llvm_unpack(begin), nat_llvm_unpack(end), nat_llvm_unpack(step), exclusive));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_each_sequence(Env *env, uint64_t sequence, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(sequence).send(env, "each"_s, {}, block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_step_negative(Env *env, uint64_t step, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(step).send(env, "<"_s, { Value::integer(0) }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_step_enumerator(Env *env, uint64_t receiver, uint64_t step, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto method = SymbolObject::intern(env->current_method()->name());
        return nat_llvm_pack(nat_llvm_unpack(receiver).send(env, "enum_for"_s, { method, nat_llvm_unpack(step) }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_step_stride(Env *env, uint64_t begin, uint64_t step, bool float_step, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (float_step)
            env->raise("TypeError", "no implicit conversion to float from {}", nat_llvm_unpack(begin).klass()->inspect_module().lowercase());
        auto stride = nat_llvm_unpack(step).to_int(env);
        return nat_llvm_pack(stride.is_negative() ? Value(-stride) : Value(stride));
    },
        native_exception, payload);
}
}
