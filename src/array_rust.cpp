#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_array_storage_reserve(ArrayStorage *, size_t) noexcept;
extern "C" void nat_rust_array_storage_copy_from(ArrayStorage *, const Value *, size_t) noexcept;
extern "C" void nat_rust_array_storage_drop(ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_resize(ArrayStorage *, size_t, uint64_t) noexcept;
extern "C" void nat_rust_array_storage_insert(ArrayStorage *, size_t, uint64_t) noexcept;
extern "C" void nat_rust_array_storage_erase(ArrayStorage *, size_t, size_t) noexcept;
extern "C" void nat_rust_array_storage_append(ArrayStorage *, const ArrayStorage *, size_t, size_t) noexcept;
extern "C" Rust::Status nat_rust_trace_array_storage(const ArrayStorage *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

static_assert(std::is_standard_layout_v<ArrayStorage>);
static_assert(sizeof(ArrayStorage) == 2 * sizeof(size_t) + sizeof(Value *));

ArrayStorage::ArrayStorage(size_t capacity) {
    set_capacity(capacity);
}

ArrayStorage::ArrayStorage(const Value *values, size_t count) {
    nat_rust_array_storage_copy_from(this, values, count);
}

ArrayStorage::ArrayStorage(const ArrayStorage &other)
    : ArrayStorage(other.data(), other.size()) { }

ArrayStorage::ArrayStorage(ArrayStorage &&other) noexcept
    : m_size { std::exchange(other.m_size, 0) }
    , m_capacity { std::exchange(other.m_capacity, 0) }
    , m_data { std::exchange(other.m_data, nullptr) } { }

ArrayStorage &ArrayStorage::operator=(ArrayStorage &&other) noexcept {
    if (this != &other) {
        nat_rust_array_storage_drop(this);
        m_size = std::exchange(other.m_size, 0);
        m_capacity = std::exchange(other.m_capacity, 0);
        m_data = std::exchange(other.m_data, nullptr);
    }
    return *this;
}

ArrayStorage::~ArrayStorage() {
    nat_rust_array_storage_drop(this);
}

void ArrayStorage::set_capacity(size_t capacity) {
    nat_rust_array_storage_reserve(this, capacity);
}

void ArrayStorage::set_size(size_t size, Value filler) {
    nat_rust_array_storage_resize(this, size, nat_llvm_pack(filler));
}

void ArrayStorage::insert(size_t index, Value value) {
    assert(index <= m_size);
    nat_rust_array_storage_insert(this, index, nat_llvm_pack(value));
}

void ArrayStorage::erase_range(size_t start, size_t end) {
    nat_rust_array_storage_erase(this, start, end);
}

void ArrayStorage::concat_slice(const ArrayStorage &other, size_t start, size_t count) {
    nat_rust_array_storage_append(this, &other, start, count);
}

ArrayStorage ArrayStorage::slice(size_t offset, size_t count) const {
    if (offset >= m_size)
        return ArrayStorage {};
    auto remaining = m_size - offset;
    return ArrayStorage { m_data + offset, count == 0 ? remaining : std::min(count, remaining) };
}

void ArrayObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload { 0 };
    auto status = nat_rust_trace_array_storage(&m_vector, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_rust_array_each(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_each_index(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_reverse_each(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_drop_while(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_map(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_map_in_place(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_filter(Env *, Block *, std::exception_ptr *, ArrayObject *, bool keep_truthy, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_filter_in_place(Env *, Block *, std::exception_ptr *, ArrayObject *, bool keep_truthy, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_minmax(Env *, Block *, std::exception_ptr *, ArrayObject *, uint64_t *payload) noexcept;

extern "C" size_t nat_rust_array_size(ArrayObject *array) noexcept {
    return array->size();
}

extern "C" bool nat_rust_array_get(ArrayObject *array, size_t index, uint64_t *value) noexcept {
    if (index >= array->size())
        return false;
    *value = nat_llvm_pack(array->at(index));
    return true;
}

extern "C" void nat_rust_array_replace_element(ArrayObject *array, size_t index, uint64_t value) noexcept {
    array->at(index) = nat_llvm_unpack(value);
}

extern "C" Rust::Status nat_rust_array_store(Env *env, ArrayObject *array, size_t index, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        array->assert_not_frozen(env);
        array->set(index, nat_llvm_unpack(value));
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_erase_range(Env *env, ArrayObject *array, size_t start, size_t end, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        array->assert_not_frozen(env);
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        array->erase_range(start, end);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_comparison(Env *env, uint64_t left, uint64_t right, const uint64_t *block_result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto lhs = nat_llvm_unpack(left);
        auto rhs = nat_llvm_unpack(right);
        auto result = block_result ? nat_llvm_unpack(*block_result) : lhs.send(env, "<=>"_s, { rhs });
        if (result.is_nil())
            env->raise("ArgumentError", "comparison of {} with {} failed", lhs.klass()->inspect_module(), rhs.klass()->inspect_module());
        return static_cast<uint64_t>(IntegerMethods::convert_to_nat_int_t(env, result));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_pair(uint64_t first, uint64_t second, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(ArrayObject::create({ nat_llvm_unpack(first), nat_llvm_unpack(second) }));
    },
        native_exception, payload);
}

static Value iterate_array(Env *env, Block *block, ArrayObject *array, SymbolObject *name, decltype(&nat_rust_array_each) iterate) {
    if (!block) {
        auto *size_block = Block::create(*env, array, ArrayObject::size_fn, 0);
        return array->send(env, "enum_for"_s, { name }, size_block);
    }

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = iterate(env, block, &native_exception, array, &payload);
    Rust::unwrap(status, payload, native_exception);
    return array;
}

Value ArrayObject::each(Env *env, Block *block) {
    return iterate_array(env, block, this, "each"_s, nat_rust_array_each);
}

Value ArrayObject::each_index(Env *env, Block *block) {
    return iterate_array(env, block, this, "each_index"_s, nat_rust_array_each_index);
}

Value ArrayObject::reverse_each(Env *env, Block *block) {
    return iterate_array(env, block, this, "reverse_each"_s, nat_rust_array_reverse_each);
}

Value ArrayObject::drop_while(Env *env, Block *block) {
    if (!block)
        return send(env, "enum_for"_s, { "drop_while"_s });

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_drop_while(env, block, &native_exception, this, &payload);
    auto offset = Rust::unwrap(status, payload, native_exception);
    return ArrayObject::create(m_vector.slice(offset, 0));
}

Value ArrayObject::map(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, ArrayObject::size_fn, 0);
        return send(env, "enum_for"_s, { "map"_s }, size_block);
    }

    auto *copy = ArrayObject::create(m_vector);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_map(env, block, &native_exception, copy, &payload);
    Rust::unwrap(status, payload, native_exception);
    return copy;
}

Value ArrayObject::map_in_place(Env *env, Block *block) {
    if (block)
        assert_not_frozen(env);
    return iterate_array(env, block, this, "map!"_s, nat_rust_array_map_in_place);
}

static Value filter_array(Env *env, Block *block, ArrayObject *copy, bool keep_truthy) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_filter(env, block, &native_exception, copy, keep_truthy, &payload);
    auto size = Rust::unwrap(status, payload, native_exception);
    if (size < copy->size())
        copy->truncate(size);
    return copy;
}

Value ArrayObject::select(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, ArrayObject::size_fn, 0);
        return send(env, "enum_for"_s, { "select"_s }, size_block);
    }

    return filter_array(env, block, ArrayObject::create(m_vector), true);
}

Value ArrayObject::reject(Env *env, Block *block) {
    if (!block) {
        Block *size_block = Block::create(*env, this, ArrayObject::size_fn, 0);
        return send(env, "enum_for"_s, { "reject"_s }, size_block);
    }

    return filter_array(env, block, ArrayObject::create(m_vector), false);
}

static Value filter_array_in_place(Env *env, Block *block, ArrayObject *array, SymbolObject *name, bool keep_truthy, bool always_return_self) {
    if (!block) {
        auto *size_block = Block::create(*env, array, ArrayObject::size_fn, 0);
        return array->send(env, "enum_for"_s, { name }, size_block);
    }

    array->assert_not_frozen(env);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_filter_in_place(env, block, &native_exception, array, keep_truthy, &payload);
    auto changed = Rust::unwrap(status, payload, native_exception);
    if (changed || always_return_self)
        return array;
    return Value::nil();
}

Value ArrayObject::select_in_place(Env *env, Block *block) {
    return filter_array_in_place(env, block, this, "select!"_s, true, false);
}

Value ArrayObject::reject_in_place(Env *env, Block *block) {
    return filter_array_in_place(env, block, this, "reject!"_s, false, false);
}

Value ArrayObject::keep_if(Env *env, Block *block) {
    return filter_array_in_place(env, block, this, "keep_if"_s, true, true);
}

Value ArrayObject::delete_if(Env *env, Block *block) {
    return filter_array_in_place(env, block, this, "delete_if"_s, false, true);
}

Value ArrayObject::minmax(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_minmax(env, block, &native_exception, this, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

}
