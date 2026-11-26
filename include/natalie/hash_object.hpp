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

    void visit_children(Visitor &) const;

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<HashKey {h} key={} val={}>", this, key().dbg_inspect(), val().dbg_inspect());
    }

private:
    HashKey(Value key, Value val, size_t hash);

    // Inline storage for HashKeyData in src/hash_object.rs.
    alignas(8) std::byte m_data[56];
};

// Mirrors HashData in src/hash_object.rs.
struct HashData {
    HashKey *key_list;
    // Rust HashTable.
    alignas(8) std::byte table[40];
    size_t iteration_depth;
    bool is_ruby2_keywords_hash;
    // Rust HashDefault.
    alignas(8) std::byte defaults[16];
};

extern "C" HashData *nat_rust_hash_data(const void *) noexcept;

// A handle for Hashes, which src/hash_object.rs allocates and lays out. It
// has no fields of its own.
class HashObject : public Object {
public:
    static HashObject *create();
    static HashObject *create(ClassObject *klass);
    static HashObject *create(Env *env, std::initializer_list<Value> items);
    static HashObject *create(Env *env, size_t argc, const Value *items);
    static HashObject *create(Env *env, const HashObject &other);

    static HashObject *create_from_words(Env *, size_t, const uint64_t *);

    static Value size_fn(Env *env, Value self, Args &&, Block *) {
        return Value::integer(static_cast<nat_int_t>(self.as_hash()->size()));
    }

    static Value ruby2_keywords_hash(Env *, Value);
    bool *ruby2_keywords_flag() { return &data()->is_ruby2_keywords_hash; }

    size_t size() const;

    bool is_empty() { return size() == 0; }

    Optional<Value> get(Env *, Value);
    Value set_default(Env *, Value);

    void put(Env *, Value, Value);
    // Internal insertion that preserves the first value and keeps keys as given.
    bool put_if_absent(Env *, Value, Value);
    Optional<Value> remove(Env *, Value);
    Value clear(Env *);

    Value default_value();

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
        return iterator { data()->key_list, this };
    }

    iterator end() const {
        return iterator { nullptr, this };
    }

    bool is_comparing_by_identity() const;
    Value delete_if(Env *, Block *);
    Value delete_key(Env *, Value, Block *);
    bool eql(Env *, Value);
    Value fetch(Env *, Value, Optional<Value> = {}, Block * = nullptr);
    bool has_key(Env *, Value);
    Value keep_if(Env *, Block *);
    Value ref(Env *, Value);
    Value values(Env *);

    Value to_hash() { return this; }

    String dbg_inspect(int indent = 0) const;

    bool is_large();

private:
    HashObject() = delete;

    HashData *data() const { return nat_rust_hash_data(this); }

    void copy_entries(Env *, const HashObject &, bool omit_nil = false);
    Value rebuild(Env *, bool compare_by_identity);

    Optional<Value> key_lookup(Env *, Value, bool remove);
    bool store_entry(Env *, Value, Value, bool only_if_absent);
    friend struct HashTableHandle;
    Value collect_entries(Env *, bool keys);
    bool compare_equal(Env *, Value, bool strict);
    void set_comparing_by_identity(bool);
    friend struct HashIterationHandle;
};
}
