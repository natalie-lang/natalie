#pragma once

#include <initializer_list>
#include <utility>

#include "natalie/array_storage.hpp"
#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "tm/vector.hpp"

namespace Natalie {

using namespace TM;

enum class ArrayPortion : uint8_t;

extern "C" ArrayStorage *nat_rust_array_storage_of(const void *) noexcept;

// A handle for Arrays, which src/array_storage.rs allocates and lays out. It
// has no fields of its own: its storage follows the object header.
class ArrayObject : public Object {
public:
    static ArrayObject *create();
    static ArrayObject *create(ClassObject *klass);
    static ArrayObject *create(size_t initial_capacity);
    static ArrayObject *create(std::initializer_list<Value> list);
    static ArrayObject *create(const ArrayObject &other);
    static ArrayObject *create(size_t argc, const Value *args);
    static ArrayObject *create(size_t argc, const Value *args, ClassObject *klass);
    static ArrayObject *create(const Vector<Value> &other);

    static Value size_fn(Env *, Value self, Args &&, Block *) {
        return Value::integer(self.as_array()->size());
    }

    ArrayObject *to_a();
    ArrayObject *to_ary() { return this; }

    size_t size() const { return storage().size(); }

    void push(Value val);

    Value first();
    Value last();

    Value pop();
    Value shift();

    Value &at(size_t index) const {
        assert(index < storage().size());
        return storage()[index];
    }

    void set(size_t index, Value value);

    Value &operator[](size_t index) const {
        assert(index < storage().size()); // TODO: remove this assertion (audit what's using this operator first though)
        return storage()[index];
    }

    void concat(ArrayObject &other) {
        storage().concat(other.storage());
    }

    void truncate(size_t new_size) {
        assert(new_size < size());
        storage().set_size(new_size);
    }

    void erase_range(size_t start, size_t end) { storage().erase_range(start, end); }

    Value *data() {
        return storage().data();
    }

    const Value *data() const {
        return storage().data();
    }

    ArrayStorage::Iterator begin() noexcept { return storage().begin(); }
    ArrayStorage::Iterator end() noexcept { return storage().end(); }

    bool is_empty() { return storage().is_empty(); }
    bool eql(Env *, Value);

    Value fetch(Env *, Value, Optional<Value>, Block *);
    Value fill(Env *, Optional<Value>, Optional<Value>, Optional<Value>, Block *);
    bool include(Env *, Value);
    Value initialize_copy(Env *, Value);
    Value ref(Env *, Value, Optional<Value> = {});
    static Value try_convert(Env *, Value);

    String dbg_inspect(int indent = 0) const;

    bool is_large() {
        return storage().capacity() >= 100;
    }

private:
    friend struct ArrayHandle;
    static ArrayObject *create(const ArrayStorage &other);
    static ArrayObject *create(ArrayStorage &&other);
    static ArrayObject *allocate(ClassObject *klass, size_t capacity);

    ArrayObject() = delete;

    ArrayStorage &storage() const { return *nat_rust_array_storage_of(this); }

    nat_int_t _resolve_index(nat_int_t) const;
    Value take_end(Env *, Optional<Value>, bool front);
    Value copy_portion(uint64_t count, ArrayPortion);
    Value find_index(Env *, Optional<Value>, Block *, bool = false);
};

}
