#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_store_range_bounds(void *, uint64_t, uint64_t, bool exclusive, bool initialized) noexcept;
extern "C" void nat_rust_copy_range_bounds(void *, const void *) noexcept;
extern "C" uint64_t nat_rust_read_range_begin(const void *) noexcept;
extern "C" uint64_t nat_rust_read_range_end(const void *) noexcept;
extern "C" bool nat_rust_read_range_exclusive(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_range_bounds(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_validate_range_bounds(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_initialize_range_bounds(Env *, void *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_compare_range(Env *, uint64_t, uint64_t, bool, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

RangeObject::RangeObject()
    : RangeObject(GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class()) { }

RangeObject::RangeObject(ClassObject *klass)
    : Object { Object::Type::Range, klass } {
    nat_rust_store_range_bounds(m_bounds, nat_llvm_pack(Value::nil()), nat_llvm_pack(Value::nil()), false, false);
}

RangeObject::RangeObject(const RangeObject &other)
    : Object { other } {
    nat_rust_copy_range_bounds(m_bounds, other.m_bounds);
}

RangeObject::RangeObject(Value begin, Value end, bool exclusive)
    : Object { Object::Type::Range, GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class() } {
    nat_rust_store_range_bounds(m_bounds, nat_llvm_pack(begin), nat_llvm_pack(end), exclusive, true);
}

RangeObject *RangeObject::create(Env *env, Value begin, Value end, bool exclusive) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_validate_range_bounds(env, nat_llvm_pack(begin), nat_llvm_pack(end), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    auto *range = new RangeObject(begin, end, exclusive);
    range->freeze();
    return range;
}

Value RangeObject::begin() const {
    return nat_llvm_unpack(nat_rust_read_range_begin(m_bounds));
}

Value RangeObject::end() const {
    return nat_llvm_unpack(nat_rust_read_range_end(m_bounds));
}

bool RangeObject::exclude_end() const {
    return nat_rust_read_range_exclusive(m_bounds);
}

void RangeObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_range_bounds(m_bounds, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" const void *nat_rust_range_bounds(uint64_t receiver) noexcept {
    return nat_llvm_unpack(receiver).as_range()->m_bounds;
}

Rust::Status RangeObject::initialize_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 2, 3);
        auto *range = self.as_range();
        range->assert_not_frozen(env);
        auto freeze = range->klass() == GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class();
        auto exclusive = args.maybe_at(2).value_or(Value::False()).is_truthy();
        auto status = nat_rust_initialize_range_bounds(env, range->m_bounds, nat_llvm_pack(args[0]), nat_llvm_pack(args[1]), exclusive, native_exception, payload);
        if (status == Rust::Status::Ok) {
            if (freeze)
                range->freeze();
            *payload = nat_llvm_pack(self);
        }
        return status;
    },
        native_exception, payload);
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
    BadBounds,
    AlreadyInitialized,
    EndlessLast,
    NegativeLastCount,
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
        case RangeErrorKind::BadBounds:
            env->raise("ArgumentError", "bad value for range");
        case RangeErrorKind::AlreadyInitialized:
            env->raise("NameError", "'initialize' called twice");
        case RangeErrorKind::EndlessLast:
            env->raise("RangeError", "cannot get the last element of endless range");
        case RangeErrorKind::NegativeLastCount:
            env->raise("ArgumentError", "negative array size");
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
    auto status = nat_rust_range_to_a(env, nat_llvm_pack(begin()), nat_llvm_pack(end()), exclude_end(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status RangeObject::to_a_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *range = self.as_range();
        return nat_rust_range_to_a(env, nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *range = self.as_range();
        return nat_rust_range_each(env, nat_llvm_pack(self), nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::first_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto *range = self.as_range();
        auto count = args.maybe_at(0);
        return nat_rust_range_first(env, nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), nat_llvm_pack(count.value_or(Value::nil())), count.has_value(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::include_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        auto *range = self.as_range();
        return nat_rust_range_include(env, nat_llvm_pack(self), nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), nat_llvm_pack(args[0]), native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_format(Env *, uint64_t, uint64_t, uint64_t, bool, bool, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status RangeObject::format_checked(Env *env, Value self, Args &&args, bool inspect, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto *range = self.as_range();
        return nat_rust_range_format(env, nat_llvm_pack(self), nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), inspect, FiberObject::current()->recursion_slot(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::inspect_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return format_checked(env, self, std::move(args), true, native_exception, payload);
}

Rust::Status RangeObject::to_s_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return format_checked(env, self, std::move(args), false, native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_last(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status RangeObject::last_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        return nat_rust_range_last(env, nat_llvm_pack(self), nat_llvm_pack(args.at(0, Value::nil())), args.size() != 0, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_subtract_offset(uint64_t value, int64_t offset, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).integer() - Integer(offset));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_array_last(Env *env, uint64_t array, uint64_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(array).as_array()->last(env, nat_llvm_unpack(count)));
    },
        native_exception, payload);
}

String RangeObject::dbg_inspect(int indent) const {
    auto dots = exclude_end() ? "..." : "..";
    return String::format("<RangeObject {h} {}{}{}>", this, begin().dbg_inspect(indent), dots, end().dbg_inspect());
}

Rust::Status RangeObject::compare_checked(Env *env, Value self, Args &&args, bool strict, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 1);
        return nat_rust_compare_range(env, nat_llvm_pack(self), nat_llvm_pack(args[0]), strict, FiberObject::current()->recursion_slot(), native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status RangeObject::eq_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return compare_checked(env, self, std::move(args), false, native_exception, payload);
}

Rust::Status RangeObject::eql_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return compare_checked(env, self, std::move(args), true, native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_bsearch(Env *, uint64_t, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status RangeObject::bsearch_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_range_bsearch(env, nat_llvm_pack(self), block, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_bsearch_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(receiver).as_range()->enum_for(env, "bsearch"));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_bsearch_type_error(Env *env, uint64_t begin, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "can't do binary search for {}", nat_llvm_unpack(begin).klass()->inspect_module());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_step(Env *, uint64_t, uint64_t, uint64_t, bool, uint64_t, Block *, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status RangeObject::step_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 0, 1);
        auto *range = self.as_range();
        return nat_rust_range_step(env, nat_llvm_pack(self), nat_llvm_pack(range->begin()), nat_llvm_pack(range->end()), range->exclude_end(), nat_llvm_pack(args.maybe_at(0).value_or(Value::nil())), block, native_exception, payload);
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
