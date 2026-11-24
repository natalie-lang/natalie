#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstring>
#include <tm/hashmap.hpp>

namespace Natalie {

extern "C" void nat_rust_array_storage_reserve(ArrayStorage *, size_t) noexcept;
extern "C" void nat_rust_array_storage_copy_from(ArrayStorage *, const Value *, size_t) noexcept;
extern "C" void nat_rust_array_storage_replace(ArrayStorage *, const ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_move(ArrayStorage *, ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_drop(ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_resize(ArrayStorage *, size_t, uint64_t) noexcept;
extern "C" void nat_rust_array_storage_initialize(ArrayStorage *, size_t, uint64_t, bool) noexcept;
extern "C" bool nat_rust_array_storage_fill(ArrayStorage *, size_t, int64_t, uint64_t, bool by_block) noexcept;
extern "C" void nat_rust_array_storage_insert(ArrayStorage *, size_t, uint64_t) noexcept;
extern "C" void nat_rust_array_storage_erase(ArrayStorage *, size_t, size_t) noexcept;
extern "C" void nat_rust_array_storage_append(ArrayStorage *, const ArrayStorage *, size_t, size_t) noexcept;
extern "C" bool nat_rust_array_storage_append_padded(ArrayStorage *, const ArrayStorage *, size_t, size_t) noexcept;
extern "C" bool nat_rust_array_storage_concat_copy(ArrayStorage *, const ArrayStorage *, const ArrayStorage *) noexcept;
extern "C" bool nat_rust_array_storage_repeat(ArrayStorage *, const ArrayStorage *, uint64_t times) noexcept;
extern "C" void nat_rust_array_storage_copy_non_nil(const ArrayStorage *, ArrayStorage *) noexcept;
extern "C" bool nat_rust_array_storage_compact(ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_reverse(ArrayStorage *) noexcept;
extern "C" void nat_rust_array_storage_rotate(ArrayStorage *, int64_t count) noexcept;
extern "C" uint64_t nat_rust_array_storage_at(const ArrayStorage *, int64_t index) noexcept;
extern "C" bool nat_rust_array_storage_take_at(ArrayStorage *, int64_t index, bool frozen, uint64_t *value) noexcept;
extern "C" bool nat_rust_array_storage_take_end(ArrayStorage *, ArrayStorage *, uint64_t requested, bool front, bool frozen) noexcept;
extern "C" int64_t nat_rust_array_resolve_index(size_t size, int64_t index) noexcept;
extern "C" Rust::Status nat_rust_trace_array_storage(const ArrayStorage *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

enum class ArrayPortion : uint8_t {
    First = 0,
    Last = 1,
    Drop = 2,
};

extern "C" void nat_rust_array_storage_copy_portion(const ArrayStorage *, ArrayStorage *, uint64_t requested, ArrayPortion) noexcept;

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

ArrayStorage::ArrayStorage(ArrayStorage &&other) noexcept {
    *this = std::move(other);
}

ArrayStorage &ArrayStorage::operator=(ArrayStorage &&other) noexcept {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_array_storage_move(this, &other);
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

void ArrayObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload { 0 };
    auto status = nat_rust_trace_array_storage(&m_vector, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

Value ArrayObject::compact(Env *) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *copy = ArrayObject::create();
    nat_rust_array_storage_copy_non_nil(&m_vector, &copy->m_vector);
    return copy;
}

Value ArrayObject::compact_in_place(Env *env) {
    assert_not_frozen(env);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    if (nat_rust_array_storage_compact(&m_vector))
        return this;
    return Value::nil();
}

Value ArrayObject::reverse(Env *env) {
    auto *copy = ArrayObject::create(m_vector);
    return copy->reverse_in_place(env);
}

Value ArrayObject::reverse_in_place(Env *env) {
    assert_not_frozen(env);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_array_storage_reverse(&m_vector);
    return this;
}

Value ArrayObject::rotate(Env *env, Optional<Value> value) {
    auto count = value ? IntegerMethods::convert_to_nat_int_t(env, value.value()) : 1;
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *copy = ArrayObject::create(m_vector);
    nat_rust_array_storage_rotate(&copy->m_vector, count);
    return copy;
}

Value ArrayObject::rotate_in_place(Env *env, Optional<Value> value) {
    auto count = value ? IntegerMethods::convert_to_nat_int_t(env, value.value()) : 1;
    assert_not_frozen(env);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_array_storage_rotate(&m_vector, count);
    return this;
}

static uint64_t array_count(Env *env, Value value, const char *negative_error) {
    auto count = IntegerMethods::convert_to_nat_int_t(env, value);
    if (count < 0)
        env->raise("ArgumentError", negative_error);
    return static_cast<uint64_t>(count);
}

Value ArrayObject::add(Env *env, Value other) {
    auto *volatile right = other.to_ary(env);
    std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    if (!nat_rust_array_storage_concat_copy(&result->m_vector, &m_vector, &right->m_vector)) {
        lock.unlock();
        env->raise("ArgumentError", "array size too big");
    }
    return result;
}

Value ArrayObject::multiply(Env *env, Value factor) {
    auto separator = StringObject::try_convert(env, factor);
    if (separator.is_string())
        return join(env, separator);

    auto times = array_count(env, factor, "negative argument");
    std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    if (!nat_rust_array_storage_repeat(&result->m_vector, &m_vector, times)) {
        lock.unlock();
        env->raise("ArgumentError", "argument too big");
    }
    return result;
}

static void append_array(Env *env, ArrayObject *target, ArrayObject *source) {
    auto *volatile source_owner = source;
    std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *array = source_owner;
    if (array->is_empty())
        return;
    if (target->is_frozen()) {
        lock.unlock();
        target->assert_not_frozen(env);
    }
    target->concat(*array);
}

extern "C" Rust::Status nat_rust_array_concat_operand(Env *env, ArrayObject *target, const Args *args, size_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        append_array(env, target, (*args)[index].to_ary(env));
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_concat_finish(Env *env, ArrayObject *receiver, ArrayObject *staged, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        append_array(env, receiver, staged);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_concat(Env *, ArrayObject *, ArrayObject *, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

Value ArrayObject::concat(Env *env, Args &&args) {
    assert_not_frozen(env);
    auto count = args.size();
    if (count == 0)
        return this;

    auto *destination = count == 1 ? this : ArrayObject::create();
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_concat(env, this, destination, &args, count, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

Value ArrayObject::copy_portion(uint64_t count, ArrayPortion portion) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    nat_rust_array_storage_copy_portion(&m_vector, &result->m_vector, count, portion);
    return result;
}

Value ArrayObject::first() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_llvm_unpack(nat_rust_array_storage_at(&m_vector, 0));
}

Value ArrayObject::last() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_llvm_unpack(nat_rust_array_storage_at(&m_vector, -1));
}

Value ArrayObject::first(Env *env, Optional<Value> count) {
    if (!count)
        return first();
    return copy_portion(array_count(env, count.value(), "negative array size"), ArrayPortion::First);
}

Value ArrayObject::last(Env *env, Optional<Value> count) {
    if (!count)
        return last();
    return copy_portion(array_count(env, count.value(), "negative array size"), ArrayPortion::Last);
}

Value ArrayObject::drop(Env *env, Value count) {
    return copy_portion(array_count(env, count, "attempt to drop negative size"), ArrayPortion::Drop);
}

static Value take_array_at(Env *env, ArrayObject *array, ArrayStorage &storage, int64_t index) {
    std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
    uint64_t value;
    if (!nat_rust_array_storage_take_at(&storage, index, env && array->is_frozen(), &value)) {
        lock.unlock();
        array->assert_not_frozen(env);
        NAT_UNREACHABLE();
    }
    return nat_llvm_unpack(value);
}

Value ArrayObject::pop() {
    return take_array_at(nullptr, this, m_vector, -1);
}

Value ArrayObject::shift() {
    return take_array_at(nullptr, this, m_vector, 0);
}

Value ArrayObject::delete_at(Env *env, Value index) {
    auto offset = IntegerMethods::convert_to_nat_int_t(env, index);
    return take_array_at(env, this, m_vector, offset);
}

Value ArrayObject::take_end(Env *env, Optional<Value> count, bool front) {
    assert_not_frozen(env);
    if (!count)
        return take_array_at(env, this, m_vector, front ? 0 : -1);

    auto requested = array_count(env, count.value(), "negative array size");

    std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto *result = ArrayObject::create();
    // MRI rechecks freezing after coercion for a nonempty shift only.
    if (!nat_rust_array_storage_take_end(&m_vector, &result->m_vector, requested, front, front && is_frozen())) {
        lock.unlock();
        assert_not_frozen(env);
        NAT_UNREACHABLE();
    }
    return result;
}

Value ArrayObject::pop(Env *env, Optional<Value> count) {
    return take_end(env, count, false);
}

Value ArrayObject::shift(Env *env, Optional<Value> count) {
    return take_end(env, count, true);
}

Value ArrayObject::ref(Env *env, Value index, Optional<Value> length) {
    return slice(env, index, length, false);
}

enum class ArrayAssignmentResult : uint8_t {
    Ok = 0,
    NegativeLength = 1,
    StartOutOfRange = 2,
    IndexTooLarge = 3,
    ArrayTooLarge = 4,
    Frozen = 5,
};

extern "C" bool nat_rust_array_assignment_range(size_t, int64_t, int64_t, bool inclusive, int64_t *resolved, int64_t *width) noexcept;
extern "C" ArrayAssignmentResult nat_rust_array_storage_splice(ArrayStorage *, int64_t start, int64_t width, const ArrayStorage *replacement, uint64_t value, bool frozen) noexcept;
extern "C" ArrayAssignmentResult nat_rust_array_storage_insert_args(ArrayStorage *, int64_t index, const Value *, size_t count, bool frozen) noexcept;

static void check_assignment(Env *env, ArrayObject *array, ArrayAssignmentResult status, int64_t index, int64_t width, size_t minimum_magnitude) {
    switch (status) {
    case ArrayAssignmentResult::Ok:
        return;
    case ArrayAssignmentResult::NegativeLength:
        env->raise("IndexError", "negative length ({})", width);
    case ArrayAssignmentResult::StartOutOfRange:
        env->raise("IndexError", "index {} too small for array; minimum: -{}", index, minimum_magnitude);
    case ArrayAssignmentResult::IndexTooLarge:
        env->raise("IndexError", "index {} too big", index);
    case ArrayAssignmentResult::ArrayTooLarge:
        env->raise("ArgumentError", "array size too big");
    case ArrayAssignmentResult::Frozen:
        array->assert_not_frozen(env);
        break;
    }
    NAT_UNREACHABLE();
}

Value ArrayObject::refeq(Env *env, Value index, Value size_or_value, Optional<Value> replacement) {
    assert_not_frozen(env);
    auto value = replacement.value_or(size_or_value);
    int64_t start;
    int64_t width = 1;
    bool splice = replacement.has_value();
    if (!splice && index.is_range()) {
        auto original_size = size();
        auto *range = index.as_range();
        auto begin = range->begin();
        auto end = range->end();
        auto offset = begin.is_nil() ? 0 : IntegerMethods::convert_to_nat_int_t(env, begin);
        auto stop = end.is_nil() ? -1 : IntegerMethods::convert_to_nat_int_t(env, end);
        if (!nat_rust_array_assignment_range(original_size, offset, stop, end.is_nil() || !range->exclude_end(), &start, &width))
            env->raise("RangeError", "{} out of range", index.inspected(env));
        splice = true;
    } else {
        start = IntegerMethods::convert_to_nat_int_t(env, index);
        if (splice)
            width = IntegerMethods::convert_to_nat_int_t(env, size_or_value);
    }

    auto converted = splice ? try_convert(env, value) : Value::nil();
    // Keep the converted array's cell visible to GC while acquiring the lock.
    auto *volatile rhs_owner = converted.is_array() ? converted.as_array() : nullptr;
    ArrayAssignmentResult status;
    size_t length;
    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        length = size();
        auto *owner = rhs_owner;
        auto *rhs = owner ? &owner->m_vector : nullptr;
        status = nat_rust_array_storage_splice(&m_vector, start, width, rhs, nat_llvm_pack(value), is_frozen());
    }
    check_assignment(env, this, status, start, width, length);
    return value;
}

static Value insert_array_args(Env *env, ArrayObject *array, ArrayStorage &storage, int64_t index, const Args &args, size_t skip) {
    auto count = args.size() - skip;
    if (count == 0)
        return array;

    ArrayAssignmentResult status;
    size_t length;
    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        // Coercion can relocate the fiber's argument stack. Borrow it only
        // once we're ready to copy, with no Ruby callbacks in between.
        auto *values = args.data() + skip;
#ifdef NAT_GC_GUARD
        for (size_t i = 0; i < count; ++i)
            NAT_GC_GUARD_VALUE(values[i]);
#endif
        length = storage.size();
        status = nat_rust_array_storage_insert_args(&storage, index, values, count, array->is_frozen());
    }
    check_assignment(env, array, status, index, 0, length + 1);
    return array;
}

Value ArrayObject::insert(Env *env, Args &&args) {
    assert_not_frozen(env);
    auto index = IntegerMethods::convert_to_nat_int_t(env, args[0]);
    return insert_array_args(env, this, m_vector, index, args, 1);
}

Value ArrayObject::unshift(Env *env, Args &&args) {
    assert_not_frozen(env);
    return insert_array_args(env, this, m_vector, 0, args, 0);
}

Value ArrayObject::push(Env *env, Args &&args) {
    assert_not_frozen(env);
    return insert_array_args(env, this, m_vector, -1, args, 0);
}

enum class SequenceSliceResult : uint8_t {
    Invalid = 0,
    Valid = 1,
    OutOfRange = 2,
    ZeroStep = 3,
};

extern "C" SequenceSliceResult nat_rust_array_storage_copy_sequence(const ArrayStorage *, ArrayStorage *, const int64_t *begin, const int64_t *end, int64_t step, bool exclude_end) noexcept;

Value ArrayObject::slice_sequence(Env *env, Value index) {
    auto *sequence = index.as_enumerator_arithmetic_sequence();
    auto step = IntegerMethods::convert_to_nat_int_t(env, sequence->step());
    auto begin_value = sequence->begin();
    auto end_value = sequence->end();
    auto convert = [&](Value value) -> int64_t {
        return value.is_nil() ? 0 : IntegerMethods::convert_to_nat_int_t(env, value);
    };
    int64_t begin, end;
    if (step < 0) {
        end = convert(end_value);
        begin = convert(begin_value);
    } else {
        begin = convert(begin_value);
        end = convert(end_value);
    }

    SequenceSliceResult status;
    ArrayObject *result;
    {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        result = ArrayObject::create();
        status = nat_rust_array_storage_copy_sequence(
            &m_vector, &result->m_vector, begin_value.is_nil() ? nullptr : &begin,
            end_value.is_nil() ? nullptr : &end, step, sequence->exclude_end());
    }
    switch (status) {
    case SequenceSliceResult::Valid:
        return result;
    case SequenceSliceResult::Invalid:
        return Value::nil();
    case SequenceSliceResult::OutOfRange:
        env->raise("RangeError", "{} out of range", index.inspected(env));
    case SequenceSliceResult::ZeroStep:
        env->raise("ArgumentError", "slice step cannot be zero");
    }
    NAT_UNREACHABLE();
}

Value ArrayObject::slice_in_place(Env *env, Value index, Optional<Value> length) {
    assert_not_frozen(env);
    return slice(env, index, length, true);
}

enum class ArraySliceEnd : uint8_t {
    Length = 0,
    Inclusive = 1,
    Exclusive = 2,
};

struct ArraySliceBounds {
    size_t start;
    size_t count;
};

enum class ArraySliceResult : uint8_t {
    Invalid = 0,
    Valid = 1,
    Overflow = 2,
};

extern "C" ArraySliceResult nat_rust_array_slice_bounds(size_t, int64_t, int64_t, ArraySliceEnd, bool remove, ArraySliceBounds *) noexcept;

Value ArrayObject::slice(Env *env, Value index_obj, Optional<Value> length, bool remove) {
    auto extract = [&](nat_int_t start, nat_int_t end, ArraySliceEnd end_kind) -> Value {
        std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
        ArraySliceBounds bounds;
        auto status = nat_rust_array_slice_bounds(size(), start, end, end_kind, remove, &bounds);
        if (status == ArraySliceResult::Invalid)
            return Value::nil();
        if (status == ArraySliceResult::Overflow) {
            lock.unlock();
            env->raise("ArgumentError", "array size too big");
        }
        if (remove && bounds.count != 0 && is_frozen()) {
            lock.unlock();
            assert_not_frozen(env);
        }

        auto *result = ArrayObject::create();
        result->m_vector.concat_slice(m_vector, bounds.start, bounds.count);
        if (remove)
            m_vector.erase_range(bounds.start, bounds.start + bounds.count);
        return result;
    };

    if (length) {
        auto start = IntegerMethods::convert_to_nat_int_t(env, index_obj);
        auto count = IntegerMethods::convert_to_nat_int_t(env, length.value());
        return extract(start, count, ArraySliceEnd::Length);
    }

    if (index_obj.is_range()) {
        auto *range = index_obj.as_range();
        auto begin = range->begin();
        auto end = range->end();
        auto start = begin.is_nil() ? 0 : IntegerMethods::convert_to_nat_int_t(env, begin);
        auto stop = end.is_nil() ? static_cast<nat_int_t>(size()) : IntegerMethods::convert_to_nat_int_t(env, end);
        return extract(start, stop, range->exclude_end() ? ArraySliceEnd::Exclusive : ArraySliceEnd::Inclusive);
    }

    if (!remove && index_obj.is_enumerator_arithmetic_sequence())
        return slice_sequence(env, index_obj);

    if (!remove)
        return at(env, index_obj);

    auto offset = IntegerMethods::convert_to_nat_int_t(env, index_obj);
    return take_array_at(env, this, m_vector, offset);
}

nat_int_t ArrayObject::_resolve_index(nat_int_t index) const {
    return nat_rust_array_resolve_index(size(), index);
}

Value ArrayObject::at(Env *env, Value index) {
    auto offset = IntegerMethods::convert_to_nat_int_t(env, index);
    return nat_llvm_unpack(nat_rust_array_storage_at(&m_vector, offset));
}

// Keep this descriptor on the native stack so the collector sees the
// owning cell as well as the pointer Rust uses to access the buffer.
struct ArrayHandle {
    ArrayObject *owner;
    ArrayStorage *storage;

    static ArrayHandle from(ArrayObject *array) { return { array, &array->m_vector }; }

    ArrayHandle copy() const { return from(ArrayObject::create(*storage)); }
    Value copy_tail(uint64_t offset) const { return owner->copy_portion(offset, ArrayPortion::Drop); }
};

Value ArrayObject::initialize_copy(Env *env, Value other) {
    // Ruby 4.0.9 checks the frozen flag before coercing the source.
    assert_not_frozen(env);
    auto *source = other.to_ary(env);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_array_storage_replace(&m_vector, &source->m_vector);
    return this;
}

Value ArrayObject::clear(Env *env) {
    assert_not_frozen(env);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    m_vector.clear();
    return this;
}

extern "C" Rust::Status nat_rust_array_initialize(Env *, Block *, std::exception_ptr *, const ArrayHandle *, const uint64_t *size, const uint64_t *value, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_initialize_from_array(Env *env, ArrayObject *array, uint64_t source, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto converted = ArrayObject::try_convert(env, nat_llvm_unpack(source));
        if (converted.is_nil())
            return false;
        array->initialize_copy(env, converted);
        return true;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_initialize_size_error(Env *env, bool negative, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", negative ? "negative array size" : "array size too big");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_prepare_initialize(Env *env, const ArrayHandle *array, size_t length, uint64_t value, bool by_block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        array->owner->assert_not_frozen(env);
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        nat_rust_array_storage_initialize(array->storage, length, value, by_block);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_initialize_store(Env *env, const ArrayHandle *array, size_t index, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        array->owner->assert_not_frozen(env);
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        array->owner->set(index, nat_llvm_unpack(value));
        array->storage->set_size(index + 1);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_warn_unused_initialize_block(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        env->verbose_warn("given block not used");
        return 0;
    },
        native_exception, payload);
}

Value ArrayObject::initialize(Env *env, Optional<Value> size, Optional<Value> value, Block *block) {
    assert_not_frozen(env);
    ArrayHandle handle { this, &m_vector };
    auto size_word = nat_llvm_pack(size.value_or(Value::nil()));
    auto value_word = nat_llvm_pack(value.value_or(Value::nil()));
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_initialize(env, block, &native_exception, &handle, size ? &size_word : nullptr, value ? &value_word : nullptr, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

struct ArrayOperand {
    int64_t start;
    int64_t end;
    bool is_range;
    bool exclude_end;
};

extern "C" Rust::Status nat_rust_array_values_at(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const Args *, size_t, uint64_t *) noexcept;

static bool array_range_components(Env *env, Value operand, Value &begin, Value &end, bool &exclude_end) {
    if (operand.is_range()) {
        auto range = operand.as_range();
        begin = range->begin();
        end = range->end();
        exclude_end = range->exclude_end();
        return true;
    }
    if (operand.is_fixnum() || operand.is_enumerator_arithmetic_sequence() || !operand.respond_to(env, "begin"_s))
        return false;
    begin = operand.send(env, "begin"_s);
    if (!operand.respond_to(env, "end"_s))
        return false;
    end = operand.send(env, "end"_s);
    if (!operand.respond_to(env, "exclude_end?"_s))
        return false;
    exclude_end = operand.send(env, "exclude_end?"_s).is_truthy();
    return true;
}

static ArrayOperand convert_array_operand(Env *env, Value operand, bool allow_range) {
    Value begin, end;
    bool exclude_end = false;
    if (allow_range && array_range_components(env, operand, begin, end, exclude_end)) {
        auto start = begin.is_nil() ? 0 : IntegerMethods::convert_to_nat_int_t(env, begin);
        auto stop = end.is_nil() ? -1 : IntegerMethods::convert_to_nat_int_t(env, end);
        return { start, stop, true, !end.is_nil() && exclude_end };
    }
    return { IntegerMethods::convert_to_nat_int_t(env, operand), 0, false, false };
}

extern "C" Rust::Status nat_rust_array_values_operand(Env *env, const Args *args, size_t index, ArrayOperand *output, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        *output = convert_array_operand(env, (*args)[index], true);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_values_range_error(Env *env, const Args *args, size_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RangeError", "{} out of range", (*args)[index].inspected(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_values_append(Env *env, const ArrayHandle *source, const ArrayHandle *destination, size_t start, size_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
        if (!nat_rust_array_storage_append_padded(destination->storage, source->storage, start, count)) {
            auto index = destination->storage->size() + count - 1;
            lock.unlock();
            env->raise("IndexError", "index {} too big", index);
        }
        return 0;
    },
        native_exception, payload);
}

Value ArrayObject::values_at(Env *env, Args &&args) {
    auto *result = ArrayObject::create(args.size());
    ArrayHandle source { this, &m_vector };
    ArrayHandle destination { result, &result->m_vector };
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_values_at(env, &native_exception, &source, &destination, &args, args.size(), &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

extern "C" Rust::Status nat_rust_array_fill(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t value, uint64_t start, uint64_t length, bool allow_range, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_fill_operand(Env *env, uint64_t start, bool allow_range, ArrayOperand *output, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        *output = convert_array_operand(env, nat_llvm_unpack(start), allow_range);
        return 0;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_fill_range_error(Env *env, uint64_t range, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RangeError", "{} out of range", nat_llvm_unpack(range).inspected(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_prepare_fill(Env *env, const ArrayHandle *array, size_t start, int64_t length, uint64_t value, bool by_block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        array->owner->assert_not_frozen(env);
        std::unique_lock<std::recursive_mutex> lock(g_gc_recursive_mutex);
        if (!nat_rust_array_storage_fill(array->storage, start, length, value, by_block)) {
            lock.unlock();
            env->raise("ArgumentError", "argument too big");
        }
        return 0;
    },
        native_exception, payload);
}

Value ArrayObject::fill(Env *env, Optional<Value> object, Optional<Value> start, Optional<Value> length, Block *block) {
    if (block && length)
        env->raise("ArgumentError", "wrong number of arguments (given 3, expected 0..2)");
    if (!block && !object)
        env->raise("ArgumentError", "wrong number of arguments (given 0, expected 1..3)");
    if (block) {
        length = start;
        start = object;
    }

    ArrayHandle handle { this, &m_vector };
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_fill(env, block, &native_exception, &handle,
        nat_llvm_pack(block ? Value::nil() : object.value()), nat_llvm_pack(start.value_or(Value::nil())),
        nat_llvm_pack(length.value_or(Value::nil())), !length, &payload);
    Rust::unwrap(status, payload, native_exception);
    return this;
}

extern "C" Rust::Status nat_rust_array_fill_store(const ArrayHandle *array, size_t index, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        // Ruby 4.0.9 checks the frozen flag before the fill loop. A callback
        // can shrink the array, in which case the fill must stop at this slot.
        return index < array->storage->size()
            && nat_rust_array_storage_fill(array->storage, index, 1, value, false);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_compare_equal(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const RecursionFrame **, bool strict, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_compare_order(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const RecursionFrame **, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_find_association(Env *, std::exception_ptr *, const ArrayHandle *, uint64_t needle, size_t column, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_find_index(Env *, Block *, std::exception_ptr *, const ArrayHandle *, const uint64_t *needle, bool reverse, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_delete(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t target, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_bsearch(Env *, Block *, std::exception_ptr *, const ArrayHandle *, bool return_index, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_fetch(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t index, const uint64_t *default_value, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_fetch_values(Env *, Block *, std::exception_ptr *, const ArrayHandle *, const Args *, size_t count, uint64_t *payload) noexcept;
enum class ArrayTraversal : uint8_t {
    Each,
    EachIndex,
    ReverseEach,
    DropWhile,
};

extern "C" Rust::Status nat_rust_array_traverse(Env *, Block *, std::exception_ptr *, const ArrayHandle *, ArrayTraversal, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_map(Env *, Block *, std::exception_ptr *, const ArrayHandle *, bool in_place, uint64_t *payload) noexcept;
enum class ArrayFilter : uint8_t {
    Select,
    Reject,
    SelectInPlace,
    RejectInPlace,
    KeepIf,
    DeleteIf,
};

extern "C" Rust::Status nat_rust_array_filter(Env *, Block *, std::exception_ptr *, const ArrayHandle *, ArrayFilter, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_minmax(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_extreme(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t count, bool maximum, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_uniq(Env *, Block *, std::exception_ptr *, const ArrayHandle *, HashObject *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_sort(Env *, Block *, std::exception_ptr *, const ArrayHandle *, uint64_t *payload) noexcept;
extern "C" Rust::Status nat_rust_array_sort_by(Env *, Block *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const ArrayHandle *, uint64_t *payload) noexcept;

extern "C" Rust::Status nat_rust_array_hash(Env *, const ArrayHandle *, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_join(Env *, const ArrayHandle *, uint64_t separator, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_join_separator(Env *env, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto separator = nat_llvm_unpack(bits);
        if (separator.is_nil())
            separator = env->global_get("$,"_s);
        if (separator.is_nil())
            return nat_llvm_pack(StringObject::create("", Encoding::US_ASCII));
        return nat_llvm_pack(separator.to_str(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_join_item(Env *env, uint64_t bits, bool *nested, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto item = nat_llvm_unpack(bits);
        *nested = item.is_array();
        if (*nested || item.is_string())
            return bits;
        auto to_s = "to_s"_s;
        if (item.is_integer())
            return nat_llvm_pack(item.send(env, to_s));
        auto to_str = "to_str"_s;
        if (item.respond_to(env, to_str)) {
            auto converted = item.send(env, to_str);
            if (!converted.is_nil())
                return nat_llvm_pack(converted.as_string());
        }
        auto to_ary = "to_ary"_s;
        if (item.respond_to(env, to_ary)) {
            auto converted = item.send(env, to_ary);
            if (!converted.is_nil()) {
                *nested = true;
                return nat_llvm_pack(converted.as_array());
            }
        }
        if (item.respond_to(env, to_s))
            item = item.send(env, to_s);
        if (item.is_string())
            return nat_llvm_pack(item);
        env->raise("NoMethodError", "needed to_str, to_ary, or to_s");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_join_append(Env *env, uint64_t output, uint64_t item, bool first, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *string = nat_llvm_unpack(output).as_string();
        auto *element = nat_llvm_unpack(item).to_str(env);
        if (first) {
            string->set_encoding(element->encoding());
        } else if (auto compatible = EncodingObject::compatible(string, element)) {
            string->set_encoding(compatible);
        } else {
            string->encoding()->raise_compatibility_error(env, element->encoding());
        }
        string->append(element);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_join_recursive(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "recursive array join");
    },
        native_exception, payload);
}

Value ArrayObject::join(Env *env, Optional<Value> joiner) {
    auto handle = ArrayHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_join(env, &handle, nat_llvm_pack(joiner.value_or(Value::nil())), FiberObject::current()->recursion_slot(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_array_inspect(Env *, const ArrayHandle *, const RecursionFrame **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_inspect_item(Env *env, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto item = nat_llvm_unpack(bits);
        auto rendered = item.send(env, "inspect"_s);
        if (!rendered.is_string() && rendered.respond_to(env, "to_s"_s))
            rendered = item.send(env, "to_s"_s);
        if (!rendered.is_string()) {
            auto *fallback = StringObject::create();
            fallback->append_sprintf("#<%s:%#x>", rendered.klass()->inspect_module().c_str(), rendered.object_id());
            return nat_llvm_pack(fallback);
        }
        return nat_llvm_pack(rendered);
    },
        native_exception, payload);
}

Value ArrayObject::inspect(Env *env) {
    auto handle = ArrayHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_inspect(env, &handle, FiberObject::current()->recursion_slot(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_array_redundant_hash_item(Env *env, ArrayObject *array, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto item = nat_llvm_unpack(bits);
        // An equivalent recursive Array already contributes this digest.
        return item.is_array() && array->size() == item.as_array()->size() && array->eql(env, item);
    },
        native_exception, payload);
}

Value ArrayObject::hash(Env *env) {
    auto handle = ArrayHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_hash(env, &handle, FiberObject::current()->recursion_slot(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

static bool compare_equal(Env *env, const ArrayHandle &left, const ArrayHandle &right, bool strict) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_compare_equal(env, &native_exception, &left, &right, FiberObject::current()->recursion_slot(), strict, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

bool ArrayObject::eq(Env *env, Value other) {
    if (other == this)
        return true;

    if (!other.is_array()) {
        return other.send(env, "respond_to?"_s, { "to_ary"_s }).is_truthy()
            && other.send(env, "=="_s, { this }).is_truthy();
    }
    auto right = other.as_array();
    return compare_equal(env, { this, &m_vector }, { right, &right->m_vector }, false);
}

bool ArrayObject::eql(Env *env, Value other) {
    if (other == this)
        return true;
    if (!other.is_array())
        return false;

    auto right = other.as_array();
    return compare_equal(env, { this, &m_vector }, { right, &right->m_vector }, true);
}

Value ArrayObject::cmp(Env *env, Value other) {
    Value converted = try_convert(env, other);
    if (converted.is_nil())
        return converted;
    if (converted == this)
        return Value::integer(0);

    auto right = converted.as_array();
    ArrayHandle left_handle { this, &m_vector };
    ArrayHandle right_handle { right, &right->m_vector };
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_compare_order(env, &native_exception, &left_handle, &right_handle, FiberObject::current()->recursion_slot(), &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_array_association_row(Env *env, uint64_t item, size_t column, uint64_t *key, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto row = ArrayObject::try_convert(env, nat_llvm_unpack(item));
        if (row.is_nil())
            return nat_llvm_pack(Value::nil());
        auto *array = row.as_array();
        if (array->size() <= column)
            return nat_llvm_pack(Value::nil());
        *key = nat_llvm_pack((*array)[column]);
        return nat_llvm_pack(row);
    },
        native_exception, payload);
}

static Value find_association(Env *env, const ArrayHandle &array, Value needle, size_t column) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_find_association(env, &native_exception, &array, nat_llvm_pack(needle), column, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::assoc(Env *env, Value needle) {
    return find_association(env, { this, &m_vector }, needle, 0);
}

Value ArrayObject::rassoc(Env *env, Value needle) {
    return find_association(env, { this, &m_vector }, needle, 1);
}

Value ArrayObject::find_index(Env *env, Optional<Value> object, Block *block, bool search_reverse) {
    if (object && block)
        env->warn("given block not used");

    ArrayHandle handle { this, &m_vector };
    uint64_t needle = object ? nat_llvm_pack(object.value()) : 0;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_find_index(env, block, &native_exception, &handle, object ? &needle : nullptr, search_reverse, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

bool ArrayObject::include(Env *env, Value item) {
    return !find_index(env, item, nullptr).is_nil();
}

Value ArrayObject::index(Env *env, Optional<Value> object, Block *block) {
    if (!block && !object)
        return send(env, "enum_for"_s, { "index"_s });
    return find_index(env, object, block);
}

Value ArrayObject::rindex(Env *env, Optional<Value> object, Block *block) {
    if (!block && !object)
        return send(env, "enum_for"_s, { "rindex"_s });
    return find_index(env, object, block, true);
}

Value ArrayObject::delete_item(Env *env, Value target, Block *block) {
    ArrayHandle handle { this, &m_vector };
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_delete(env, block, &native_exception, &handle, nat_llvm_pack(target), &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

static Value bsearch_array(Env *env, Block *block, const ArrayHandle &array, bool return_index) {
    if (!block)
        return array.owner->send(env, "enum_for"_s, { return_index ? "bsearch_index"_s : "bsearch"_s });

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_bsearch(env, block, &native_exception, &array, return_index, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::bsearch(Env *env, Block *block) {
    return bsearch_array(env, block, { this, &m_vector }, false);
}

Value ArrayObject::bsearch_index(Env *env, Block *block) {
    return bsearch_array(env, block, { this, &m_vector }, true);
}

extern "C" Rust::Status nat_rust_array_index_to_i64(Env *env, uint64_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<uint64_t>(IntegerMethods::convert_to_nat_int_t(env, nat_llvm_unpack(index)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_fetch_error(Env *env, int64_t index, size_t size, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("IndexError", "index {} outside of array bounds: {}...{}", index, -static_cast<int64_t>(size), size);
    },
        native_exception, payload);
}

static Rust::Status fetch_array(Env *env, ArrayObject *array, Value index, Optional<Value> default_value, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    auto handle = ArrayHandle::from(array);
    uint64_t fallback = default_value ? nat_llvm_pack(default_value.value()) : 0;
    return nat_rust_array_fetch(env, block, native_exception, &handle, nat_llvm_pack(index), default_value ? &fallback : nullptr, payload);
}

Value ArrayObject::fetch(Env *env, Value index, Optional<Value> default_value, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = fetch_array(env, this, index, default_value, block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Rust::Status ArrayObject::fetch_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return fetch_array(env, self.as_array(), args[0], args.maybe_at(1), block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status ArrayObject::fetch_values_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    auto source = ArrayHandle::from(self.as_array());
    return nat_rust_array_fetch_values(env, block, native_exception, &source, &args, args.size(), payload);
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

extern "C" Rust::Status nat_rust_array_extreme_count_error(Env *env, int64_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "negative size ({})", count);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_sort_less(Env *env, uint64_t left, uint64_t right, const uint64_t *block_result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (block_result) {
            auto result = nat_llvm_unpack(*block_result);
            if (result.respond_to(env, "<"_s))
                return result.send(env, "<"_s, { Value::integer(0) }).is_truthy();
            env->raise("ArgumentError", "comparison of {} with 0 failed", result.klass()->inspect_module());
        }

        auto lhs = nat_llvm_unpack(left);
        auto rhs = nat_llvm_unpack(right);
        auto result = lhs.send(env, "<=>"_s, { rhs });
        if (result.is_integer())
            return result.integer() < 0;
        env->raise("ArgumentError", "comparison of {} with {} failed", lhs.klass()->inspect_module(), rhs.klass()->inspect_module());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_pair(uint64_t first, uint64_t second, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(ArrayObject::create({ nat_llvm_unpack(first), nat_llvm_unpack(second) }));
    },
        native_exception, payload);
}

static Rust::Status traverse_array(Env *env, Value self, const Args &args, Block *block, ArrayTraversal traversal, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto handle = ArrayHandle::from(self.as_array());
        return nat_rust_array_traverse(env, block, native_exception, &handle, traversal, payload);
    },
        native_exception, payload);
}

Rust::Status ArrayObject::each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_array(env, self, args, block, ArrayTraversal::Each, native_exception, payload);
}

Rust::Status ArrayObject::each_index_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_array(env, self, args, block, ArrayTraversal::EachIndex, native_exception, payload);
}

Rust::Status ArrayObject::reverse_each_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_array(env, self, args, block, ArrayTraversal::ReverseEach, native_exception, payload);
}

Rust::Status ArrayObject::drop_while_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return traverse_array(env, self, args, block, ArrayTraversal::DropWhile, native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_copy_tail(const ArrayHandle *array, uint64_t offset, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(array->copy_tail(offset)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_enumerator(Env *env, ArrayObject *array, const char *name, bool sized, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto *size_block = sized ? Block::create(*env, array, ArrayObject::size_fn, 0) : nullptr;
        Rust::CheckedExit exit;
        Value self { array };
        auto result = self.send(env, "enum_for"_s, Args { SymbolObject::intern({ name, std::strlen(name) }) }, size_block, &exit);
        *payload = exit.status == Rust::Status::Ok ? nat_llvm_pack(result) : exit.payload;
        return exit.status;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_assert_mutable(Env *env, ArrayObject *array, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        array->assert_not_frozen(env);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

static Rust::Status map_array(Env *env, Value self, const Args &args, Block *block, bool in_place, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto handle = ArrayHandle::from(self.as_array());
        return nat_rust_array_map(env, block, native_exception, &handle, in_place, payload);
    },
        native_exception, payload);
}

Rust::Status ArrayObject::map_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return map_array(env, self, args, block, false, native_exception, payload);
}

Rust::Status ArrayObject::map_in_place_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return map_array(env, self, args, block, true, native_exception, payload);
}

static Rust::Status filter_array(Env *env, Value self, const Args &args, Block *block, ArrayFilter filter, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        auto handle = ArrayHandle::from(self.as_array());
        return nat_rust_array_filter(env, block, native_exception, &handle, filter, payload);
    },
        native_exception, payload);
}

Rust::Status ArrayObject::select_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::Select, native_exception, payload);
}

Rust::Status ArrayObject::reject_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::Reject, native_exception, payload);
}

Rust::Status ArrayObject::select_in_place_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::SelectInPlace, native_exception, payload);
}

Rust::Status ArrayObject::reject_in_place_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::RejectInPlace, native_exception, payload);
}

Rust::Status ArrayObject::keep_if_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::KeepIf, native_exception, payload);
}

Rust::Status ArrayObject::delete_if_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return filter_array(env, self, args, block, ArrayFilter::DeleteIf, native_exception, payload);
}

static Value array_extreme(Env *env, const ArrayHandle &array, Optional<Value> count, Block *block, bool maximum) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_extreme(env, block, &native_exception, &array, nat_llvm_pack(count.value_or(Value::nil())), maximum, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::min(Env *env, Optional<Value> count, Block *block) {
    return array_extreme(env, ArrayHandle::from(this), count, block, false);
}

Value ArrayObject::max(Env *env, Optional<Value> count, Block *block) {
    return array_extreme(env, ArrayHandle::from(this), count, block, true);
}

Value ArrayObject::minmax(Env *env, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    ArrayHandle handle { this, &m_vector };
    auto status = nat_rust_array_minmax(env, block, &native_exception, &handle, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

static void sort_array(Env *env, Block *block, const ArrayHandle &copy) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_sort(env, block, &native_exception, &copy, &payload);
    Rust::unwrap(status, payload, native_exception);
}

static void install_array_storage(Env *env, const ArrayHandle &receiver, const ArrayHandle &source) {
    receiver.owner->assert_not_frozen(env);
    *receiver.storage = std::move(*source.storage);
}

extern "C" Rust::Status nat_rust_array_uniq_insert(Env *env, HashObject *hash, uint64_t key, uint64_t item, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return hash->put_if_absent(env, nat_llvm_unpack(key), nat_llvm_unpack(item)); }, native_exception, payload);
}

static bool collect_unique(Env *env, Block *block, const ArrayHandle &array, HashObject *hash) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_uniq(env, block, &native_exception, &array, hash, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

Value ArrayObject::uniq(Env *env, Block *block) {
    if (size() < 2)
        return ArrayObject::create(m_vector);

    auto *hash = HashObject::create();
    collect_unique(env, block, { this, &m_vector }, hash);
    return hash->values(env);
}

Value ArrayObject::uniq_in_place(Env *env, Block *block) {
    assert_not_frozen(env);
    if (size() < 2)
        return Value::nil();

    auto *hash = HashObject::create();
    ArrayHandle receiver { this, &m_vector };
    if (!collect_unique(env, block, receiver, hash))
        return Value::nil();

    auto *values = hash->values(env).as_array();
    install_array_storage(env, receiver, { values, &values->m_vector });
    return this;
}

extern "C" Rust::Status nat_rust_array_union(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const ArrayHandle *, const Args *, size_t, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_stage_operand(Env *env, const Args *args, size_t index, ArrayObject *staged, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *source = (*args)[index].to_ary(env);
        staged->push(source);
        return source->size();
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_create(size_t capacity, ArrayHandle *handle, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *array = ArrayObject::create(capacity);
        *handle = ArrayHandle::from(array);
        return nat_llvm_pack(array);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_copy(const ArrayHandle *source, ArrayHandle *copy, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *copy = source->copy();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_product_size_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RangeError", "too big to product");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_product(Env *, uint64_t receiver, const Args *, size_t count, Block *, std::exception_ptr *, uint64_t *) noexcept;

Value ArrayObject::product(Env *env, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_product(env, nat_llvm_pack(this), &args, args.size(), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" bool nat_rust_array_handle_from_value(uint64_t operand, ArrayHandle *handle) noexcept {
    auto value = nat_llvm_unpack(operand);
    if (!value.is_array())
        return false;
    *handle = ArrayHandle::from(value.as_array());
    return true;
}

extern "C" Rust::Status nat_rust_array_prepare_set(bool small, ArrayHandle *result, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (!small)
            return nat_llvm_pack(HashObject::create());
        *result = ArrayHandle::from(ArrayObject::create());
        return nat_llvm_pack(result->owner);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_union_values(Env *env, HashObject *hash, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(hash->values(env)); }, native_exception, payload);
}

static Value union_arrays(Env *env, const ArrayHandle &receiver, const ArrayHandle *other, const ArrayHandle *staged, const Args *args, size_t count) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_union(env, &native_exception, &receiver, other, staged, args, count, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::union_of(Env *env, Value other) {
    auto right = ArrayHandle::from(other.to_ary(env));
    return union_arrays(env, ArrayHandle::from(this), &right, nullptr, nullptr, 0);
}

Value ArrayObject::union_of(Env *env, Args &&args) {
    auto receiver = ArrayHandle::from(this);
    if (args.size() == 0)
        return union_arrays(env, receiver, nullptr, nullptr, nullptr, 0);
    auto staged = ArrayHandle::from(ArrayObject::create(args.size()));
    return union_arrays(env, receiver, nullptr, &staged, &args, args.size());
}

extern "C" Rust::Status nat_rust_array_difference(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const ArrayHandle *, const Args *, size_t, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_lookup_set(Env *env, HashObject *hash, uint64_t value, bool remove, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto key = nat_llvm_unpack(value);
        return remove ? hash->remove(env, key).has_value() : hash->has_key(env, key);
    },
        native_exception, payload);
}

static Value difference_arrays(Env *env, const ArrayHandle &receiver, const ArrayHandle *other, const ArrayHandle *staged, const Args *args, size_t count) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_difference(env, &native_exception, &receiver, other, staged, args, count, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::sub(Env *env, Value other) {
    auto *converted = other.to_ary(env);
    if (converted->is_empty())
        return ArrayObject::create(m_vector);
    auto right = ArrayHandle::from(converted);
    return difference_arrays(env, ArrayHandle::from(this), &right, nullptr, nullptr, 0);
}

Value ArrayObject::difference(Env *env, Args &&args) {
    if (args.size() == 0)
        return ArrayObject::create(m_vector);
    auto staged = ArrayHandle::from(ArrayObject::create(args.size()));
    return difference_arrays(env, ArrayHandle::from(this), nullptr, &staged, &args, args.size());
}

extern "C" Rust::Status nat_rust_array_intersection(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const Args *, size_t, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_array_intersects(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_intersection_operand(Env *env, const Args *args, size_t index, ArrayHandle *handle, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        *handle = ArrayHandle::from((*args)[index].to_ary(env));
        return 0;
    },
        native_exception, payload);
}

static Value intersect_arrays(Env *env, const ArrayHandle &receiver, const ArrayHandle *other, const Args *args, size_t count) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_intersection(env, &native_exception, &receiver, other, args, count, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value ArrayObject::intersection(Env *env, Value other) {
    auto right = ArrayHandle::from(other.to_ary(env));
    return intersect_arrays(env, ArrayHandle::from(this), &right, nullptr, 0);
}

Value ArrayObject::intersection(Env *env, Args &&args) {
    auto *copy = ArrayObject::create(m_vector);
    if (args.size() == 0)
        return copy;
    return intersect_arrays(env, ArrayHandle::from(copy), nullptr, &args, args.size());
}

bool ArrayObject::intersects(Env *env, Value other) {
    auto right = ArrayHandle::from(other.to_ary(env));
    auto left = ArrayHandle::from(this);
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_intersects(env, &native_exception, &left, &right, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

using FlattenPath = TM::Hashmap<ArrayObject *>;
extern "C" Rust::Status nat_rust_array_flatten(Env *, std::exception_ptr *, const ArrayHandle *, const ArrayHandle *, const ArrayHandle *, FlattenPath *, int32_t, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_array_flatten_convert(Env *env, uint64_t item, ArrayHandle *handle, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto array = ArrayObject::try_convert(env, nat_llvm_unpack(item));
        if (array.is_nil())
            return false;
        *handle = ArrayHandle::from(array.as_array());
        return true;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_flatten_mark(FlattenPath *path, ArrayObject *array, bool enter, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        if (!enter) {
            path->remove(array);
            return true;
        }
        if (path->get(array))
            return false;
        path->set(array);
        return true;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_array_flatten_recursive_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "tried to flatten recursive array");
    },
        native_exception, payload);
}

static bool flatten_array(Env *env, int32_t depth, const ArrayHandle &source, const ArrayHandle &destination) {
    auto stack = ArrayHandle::from(ArrayObject::create());
    FlattenPath path;
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_flatten(env, &native_exception, &source, &destination, &stack, &path, depth, &payload);
    return Rust::unwrap(status, payload, native_exception) != 0;
}

Value ArrayObject::flatten(Env *env, Optional<Value> depth) {
    auto level = !depth || depth->is_nil() ? -1 : IntegerMethods::convert_to_native_type<int32_t>(env, depth.value());
    if (level == 0)
        return ArrayObject::create(m_vector);
    auto *result = ArrayObject::create();
    if (flatten_array(env, level, ArrayHandle::from(this), ArrayHandle::from(result)))
        return result;
    return ArrayObject::create(m_vector);
}

Value ArrayObject::flatten_in_place(Env *env, Optional<Value> depth) {
    assert_not_frozen(env);
    auto level = !depth || depth->is_nil() ? -1 : IntegerMethods::convert_to_native_type<int32_t>(env, depth.value());
    if (level == 0)
        return Value::nil();
    auto source = ArrayHandle::from(this);
    auto result = ArrayHandle::from(ArrayObject::create());
    if (!flatten_array(env, level, source, result))
        return Value::nil();
    install_array_storage(env, source, result);
    return this;
}

Value ArrayObject::sort(Env *env, Block *block) {
    auto *copy = ArrayObject::create(m_vector);
    sort_array(env, block, { copy, &copy->m_vector });
    return copy;
}

Value ArrayObject::sort_in_place(Env *env, Block *block) {
    assert_not_frozen(env);
    if (size() < 2)
        return this;

    // Ruby comparison can mutate the receiver. Sort a private buffer, then
    // install it only after all comparisons succeed.
    auto *copy = ArrayObject::create(m_vector);
    ArrayHandle sorted { copy, &copy->m_vector };
    sort_array(env, block, sorted);
    install_array_storage(env, { this, &m_vector }, sorted);
    return this;
}

Value ArrayObject::sort_by_in_place(Env *env, Block *block) {
    if (!block) {
        auto *size_block = Block::create(*env, this, ArrayObject::size_fn, 0);
        return send(env, "enum_for"_s, { "sort_by!"_s }, size_block);
    }

    assert_not_frozen(env);
    auto count = size();
    if (count < 2)
        return this;

    auto *values = ArrayObject::create(count);
    auto *keys = ArrayObject::create(count);
    ArrayHandle receiver { this, &m_vector };
    ArrayHandle sorted { values, &values->m_vector };
    ArrayHandle cached_keys { keys, &keys->m_vector };
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = nat_rust_array_sort_by(env, block, &native_exception, &receiver, &sorted, &cached_keys, &payload);
    Rust::unwrap(status, payload, native_exception);
    install_array_storage(env, receiver, sorted);
    return this;
}

}
