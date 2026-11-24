#pragma once

#include <assert.h>
#include <cstddef>

#include "natalie/block.hpp"
#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"

namespace Natalie {

struct HashKey : public Cell {
    static HashKey *create(Value key, Value val, size_t hash) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashKey { key, val, hash };
    }

    HashKey(const HashKey &);
    HashKey &operator=(const HashKey &) = delete;

    size_t data_offset() const {
        return reinterpret_cast<uintptr_t>(m_data) - reinterpret_cast<uintptr_t>(this);
    }

    Value key() const;
    Value val() const;

    void visit_children(Visitor &) const override final;

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<HashKey {h} key={} val={}>", this, key().dbg_inspect(), val().dbg_inspect());
    }

private:
    HashKey(Value key, Value val, size_t hash);

    // Inline storage for HashKeyData in src/hash_object.rs.
    alignas(8) std::byte m_data[56];
};

class HashObject : public Object {
public:
    static HashObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashObject();
    }

    static HashObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashObject(klass);
    }

    static HashObject *create(Env *env, std::initializer_list<Value> items) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashObject(env, items);
    }

    static HashObject *create(Env *env, size_t argc, Value *items) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashObject(env, argc, items);
    }

    static HashObject *create(Env *env, const HashObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new HashObject(env, other);
    }

    static HashObject *create_from_words(Env *, size_t, const uint64_t *);
    static Value square_new(Env *, ClassObject *klass, Args &&args);

    static Value size_fn(Env *env, Value self, Args &&, Block *) {
        return self.as_hash()->size(env);
    }

    static bool is_ruby2_keywords_hash(Env *, Value);
    static Value ruby2_keywords_hash(Env *, Value);

    size_t size() const;
    Value size(Env *) const;

    bool is_empty() { return size() == 0; }

    Optional<Value> get(Env *, Value);
    static Rust::Status get_default_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value set_default(Env *, Value);

    void put(Env *, Value, Value);
    // Internal insertion that preserves the first value and keeps keys as given.
    bool put_if_absent(Env *, Value, Value);
    Optional<Value> remove(Env *, Value);
    Value clear(Env *);

    Value default_proc(Env *);
    Value set_default_proc(Env *, Value);
    void set_default_proc(ProcObject *);

    Value default_value();

    Value compact(Env *);
    Value compact_in_place(Env *);

    class iterator {
    public:
        iterator(HashKey *key, const HashObject *hash)
            : m_key { key }
            , m_hash { hash } { }

        iterator operator++();

        iterator operator++(int _) {
            iterator i = *this;
            operator++();
            return i;
        }

        HashKey &operator*() { return *m_key; }
        HashKey *operator->() { return m_key; }

        friend bool operator==(const iterator &i1, const iterator &i2) {
            return i1.m_key == i2.m_key;
        }

        friend bool operator!=(const iterator &i1, const iterator &i2) {
            return i1.m_key != i2.m_key;
        }

    private:
        // cannot be heap-allocated, because the GC is not aware of it.
        void *operator new(size_t size) = delete;

        HashKey *m_key;
        const HashObject *m_hash;
    };

    iterator begin() const {
        return iterator { m_key_list, this };
    }

    iterator end() const {
        return iterator { nullptr, this };
    }

    Value compare_by_identity(Env *);
    bool is_comparing_by_identity() const;
    Value delete_if(Env *, Block *);
    static Rust::Status delete_if_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value delete_key(Env *, Value, Block *);
    static Rust::Status each_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    bool eq(Env *, Value);
    bool eql(Env *, Value);
    bool gte(Env *, Value);
    bool gt(Env *, Value);
    bool lte(Env *, Value);
    bool lt(Env *, Value);
    Value except(Env *, Args &&);
    Value fetch(Env *, Value, Optional<Value> = {}, Block * = nullptr);
    static Rust::Status fetch_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status fetch_values_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value hash(Env *);
    bool has_key(Env *, Value);
    bool has_value(Env *, Value);
    Value initialize(Env *, Optional<Value>, Optional<Value> = {}, Block * = nullptr);
    Value inspect(Env *);
    Value keep_if(Env *, Block *);
    static Rust::Status keep_if_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value keys(Env *);
    static Rust::Status merge_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    static Rust::Status merge_in_place_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value ref(Env *, Value);
    static Rust::Status ref_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value refeq(Env *, Value, Value);
    Value slice(Env *, Args &&);
    Value replace(Env *, Value);
    Value rehash(Env *);
    Value values(Env *);

    static Rust::Status to_h_checked(Env *, Value, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;
    Value to_hash() { return this; }

    virtual void visit_children(Visitor &) const override final;

    virtual String dbg_inspect(int indent = 0) const override;

    virtual bool is_large() override;

private:
    HashObject()
        : HashObject { GlobalEnv::the()->Hash() } { }

    HashObject(Env *, std::initializer_list<Value>);
    HashObject(Env *, size_t, const Value *);

    HashObject(ClassObject *);

    HashObject(Env *, const HashObject &);

    void copy_entries(Env *, const HashObject &, bool omit_nil = false);
    Value rebuild(Env *, bool compare_by_identity);

    Optional<Value> key_lookup(Env *, Value, bool remove);
    bool store_entry(Env *, Value, Value, bool only_if_absent);
    friend struct HashTableHandle;
    Value collect_entries(Env *, bool keys);
    Value select_keys(Env *, const Args &, bool except);
    bool compare_equal(Env *, Value, bool strict);
    bool compare_subset(Env *, Value, bool reverse, bool strict);
    void set_comparing_by_identity(bool);
    friend struct HashIterationHandle;

    struct Table {
        Table();
        ~Table();
        Table(const Table &) = delete;
        Table &operator=(const Table &) = delete;

        // Inline storage for HashTable in src/hash_object.rs.
        alignas(8) std::byte data[40];
    };

    HashKey *m_key_list { nullptr };
    Table m_table;
    size_t m_iteration_depth { 0 };
    bool m_is_ruby2_keywords_hash { false };
    // Inline storage for HashDefault in src/hash_object.rs.
    alignas(8) std::byte m_default[16];
};
}
