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

class ArrayObject : public Object {
public:
    static ArrayObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject;
    }

    static ArrayObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(klass);
    }

    static ArrayObject *create(size_t initial_capacity) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(initial_capacity);
    }

    static ArrayObject *create(std::initializer_list<Value> list) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(list);
    }

    static ArrayObject *create(const ArrayObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(other);
    }

    static ArrayObject *create(size_t argc, const Value *args) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(argc, args);
    }

    static ArrayObject *create(size_t argc, const Value *args, ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(argc, args, klass);
    }

    static ArrayObject *create(const Vector<Value> &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(other);
    }

    // Array[]
    static Value square_new(Env *env, ClassObject *klass, Args &&args) {
        return ArrayObject::create(args.size(), args.data(), klass);
    }

    static Value size_fn(Env *, Value self, Args &&, Block *) {
        return Value::integer(self.as_array()->size());
    }

    ArrayObject *to_a();
    ArrayObject *to_ary() { return this; }

    size_t size() const { return m_vector.size(); }

    void push(Value val);

    Value first();
    Value last();

    Value pop();
    Value shift();

    Value &at(size_t index) const {
        assert(index < m_vector.size());
        return m_vector[index];
    }

    void set(size_t index, Value value);

    Value &operator[](size_t index) const {
        assert(index < m_vector.size()); // TODO: remove this assertion (audit what's using this operator first though)
        return m_vector[index];
    }

    void concat(ArrayObject &other) {
        m_vector.concat(other.m_vector);
    }

    void truncate(size_t new_size) {
        assert(new_size < size());
        m_vector.set_size(new_size);
    }

    void erase_range(size_t start, size_t end) { m_vector.erase_range(start, end); }

    void push_splat(Env *, Value);

    Value *data() {
        return m_vector.data();
    }

    const Value *data() const {
        return m_vector.data();
    }

    Value sort_in_place(Env *, Block *);
    Value sort_by_in_place(Env *, Block *);

    ArrayStorage::Iterator begin() noexcept { return m_vector.begin(); }
    ArrayStorage::Iterator end() noexcept { return m_vector.end(); }

    bool is_empty() { return m_vector.is_empty(); }

    Value initialize(Env *, Optional<Value>, Optional<Value>, Block *);

    Value add(Env *, Value);
    Value any(Env *, Args &&, Block *);
    Value at(Env *, Value);
    Value assoc(Env *, Value);
    Value bsearch(Env *, Block *);
    Value bsearch_index(Env *, Block *);
    Value cmp(Env *, Value);
    Value clear(Env *);
    Value compact(Env *);
    Value compact_in_place(Env *);
    Value concat(Env *, Args &&);
    Value cycle(Env *, Optional<Value>, Block *);
    Value delete_at(Env *, Value);
    static Rust::Status delete_if_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value delete_item(Env *, Value, Block *);
    Value difference(Env *, Args &&);
    Value dig(Env *, Args &&);
    Value drop(Env *, Value);
    static Rust::Status drop_while_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status each_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status each_index_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    bool eq(Env *, Value);
    bool eql(Env *, Value);
    Value fetch(Env *, Value, Optional<Value>, Block *);
    static Rust::Status fetch_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status fetch_values_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value fill(Env *, Optional<Value>, Optional<Value>, Optional<Value>, Block *);
    Value first(Env *, Optional<Value>);
    Value flatten(Env *, Optional<Value>);
    Value flatten_in_place(Env *, Optional<Value>);
    Value hash(Env *);
    bool include(Env *, Value);
    Value index(Env *, Optional<Value>, Block *);
    Value initialize_copy(Env *, Value);
    Value inspect(Env *);
    Value insert(Env *, Args &&);
    Value intersection(Env *, Value);
    Value intersection(Env *, Args &&);
    bool intersects(Env *, Value);
    Value join(Env *, Optional<Value>);
    static Rust::Status keep_if_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value last(Env *, Optional<Value>);
    Value ltlt(Env *, Value);
    static Rust::Status map_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status map_in_place_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value max(Env *, Optional<Value>, Block *);
    Value min(Env *, Optional<Value>, Block *);
    Value minmax(Env *, Block *);
    Value multiply(Env *, Value);
    Value none(Env *, Args &&, Block *);
    Value one(Env *, Args &&, Block *);
    Value pack(Env *, Value, Optional<Value>);
    Value pop(Env *, Optional<Value>);
    Value product(Env *, Args &&, Block *);
    Value push(Env *, Args &&);
    Value rassoc(Env *, Value);
    Value ref(Env *, Value, Optional<Value> = {});
    Value refeq(Env *, Value, Value, Optional<Value> = {});
    static Rust::Status reject_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status reject_in_place_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value reverse(Env *);
    static Rust::Status reverse_each_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value reverse_in_place(Env *);
    Value rindex(Env *, Optional<Value>, Block *);
    Value rotate(Env *, Optional<Value>);
    Value rotate_in_place(Env *, Optional<Value>);
    static Rust::Status select_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status select_in_place_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value shift(Env *, Optional<Value>);
    Value slice_in_place(Env *, Value, Optional<Value>);
    Value sort(Env *, Block *);
    Value sub(Env *, Value);
    static Value try_convert(Env *, Value);
    Value sum(Env *, Args &&, Block *);
    Value union_of(Env *, Value);
    Value union_of(Env *, Args &&);
    Value uniq(Env *, Block *);
    Value uniq_in_place(Env *, Block *);
    Value unshift(Env *, Args &&);
    Value to_h(Env *, Block *);
    Value values_at(Env *, Args &&);
    Value zip(Env *, Args &&, Block *);

    virtual void visit_children(Visitor &) const override final;

    virtual String dbg_inspect(int indent = 0) const override;

    virtual bool is_large() override {
        return m_vector.capacity() >= 100;
    }

private:
    friend struct ArrayHandle;
    static ArrayObject *create(const ArrayStorage &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(other);
    }

    static ArrayObject *create(ArrayStorage &&other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new ArrayObject(std::move(other));
    }

    ArrayObject()
        : Object { Object::Type::Array, GlobalEnv::the()->Array() } { }

    ArrayObject(ClassObject *klass)
        : Object { Object::Type::Array, klass } { }

    ArrayObject(size_t initial_capacity)
        : ArrayObject {} {
        m_vector.set_capacity(initial_capacity);
    }

    ArrayObject(std::initializer_list<Value> list);

    ArrayObject(const ArrayObject &other)
        : Object { other }
        , m_vector { other.m_vector } { }

    ArrayObject &operator=(ArrayObject &&other) {
        Object::operator=(std::move(other));
        m_vector = std::move(other.m_vector);
        return *this;
    }

    ArrayObject(size_t argc, const Value *args)
        : ArrayObject { argc, args, GlobalEnv::the()->Array() } { }

    ArrayObject(size_t argc, const Value *args, ClassObject *klass)
        : Object { Object::Type::Array, klass } {
        m_vector.set_capacity(argc);
        for (size_t i = 0; i < argc; i++) {
            push(args[i]);
        }
    }

    ArrayObject(const Vector<Value> &other)
        : Object { Object::Type::Array, GlobalEnv::the()->Array() }
        , m_vector { other.data(), other.size() } { }

    ArrayObject(const ArrayStorage &other)
        : Object { Object::Type::Array, GlobalEnv::the()->Array() }
        , m_vector { other } { }

    ArrayObject(ArrayStorage &&other)
        : Object { Object::Type::Array, GlobalEnv::the()->Array() }
        , m_vector { std::move(other) } { }

    ArrayStorage m_vector {};

    nat_int_t _resolve_index(nat_int_t) const;
    Value slice(Env *, Value, Optional<Value> length, bool remove);
    Value slice_sequence(Env *, Value);
    Value take_end(Env *, Optional<Value>, bool front);
    Value copy_portion(uint64_t count, ArrayPortion);
    Value find_index(Env *, Optional<Value>, Block *, bool = false);
};

}
