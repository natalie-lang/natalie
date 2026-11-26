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

extern "C" Rust::Status nat_rust_range_to_a(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_range_each_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto self = nat_llvm_unpack(receiver);
        auto *size_block = Block::create(*env, self, RangeObject::size_fn, 0);
        return nat_llvm_pack(self.send(env, "enum_for"_s, { "each"_s }, size_block));
    },
        native_exception, payload);
}

Value RangeObject::to_a(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_range_to_a(env, nat_llvm_pack(begin()), nat_llvm_pack(end()), exclude_end(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

String RangeObject::dbg_inspect(int indent) const {
    auto dots = exclude_end() ? "..." : "..";
    return String::format("<RangeObject {h} {}{}{}>", this, begin().dbg_inspect(indent), dots, end().dbg_inspect());
}

extern "C" Rust::Status nat_rust_range_bsearch_enumerator(Env *env, uint64_t receiver, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(receiver).as_range()->enum_for(env, "bsearch"));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_range_make_sequence(Env *env, uint64_t begin, uint64_t end, uint64_t step, bool exclusive, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(Enumerator::ArithmeticSequenceObject::from_range(env, env->current_method()->name(), nat_llvm_unpack(begin), nat_llvm_unpack(end), nat_llvm_unpack(step), exclusive));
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

extern "C" void nat_rust_freeze_if_range_instance(RangeObject *range) noexcept {
    if (range->klass() == GlobalEnv::the()->Object()->const_fetch("Range"_s).as_class())
        range->freeze();
}

}
