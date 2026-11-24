#pragma once

#include <cassert>
#include <utility>

#include "natalie/value.hpp"

namespace Natalie {

// C++ access to the Rust-owned element buffer. Keep the fields in the same
// order as ArrayStorage in src/array_storage.rs.
class ArrayStorage {
public:
    explicit ArrayStorage(size_t capacity = 10);
    ArrayStorage(const Value *, size_t count);
    ArrayStorage(const ArrayStorage &);
    ArrayStorage(ArrayStorage &&) noexcept;
    ArrayStorage &operator=(ArrayStorage &&) noexcept;
    ~ArrayStorage();

    size_t size() const { return m_size; }
    size_t capacity() const { return m_capacity; }
    bool is_empty() const { return m_size == 0; }
    Value *data() { return m_data; }
    const Value *data() const { return m_data; }

    Value &operator[](size_t index) const { return m_data[index]; }
    Value &at(size_t index) const {
        assert(index < m_size);
        return m_data[index];
    }

    void clear() { set_size(0); }
    void set_size(size_t size) {
        assert(size <= m_size);
        m_size = size;
    }
    void set_size(size_t, Value filler);
    void set_capacity(size_t);
    void insert(size_t index, Value);
    void push(Value value) { insert(m_size, value); }
    void push_front(Value value) { insert(0, value); }
    Value pop() {
        assert(m_size != 0);
        return m_data[--m_size];
    }
    Value pop_front() {
        auto value = at(0);
        remove(0);
        return value;
    }
    void remove(size_t index) {
        assert(index < m_size);
        erase_range(index, index + 1);
    }
    void erase_range(size_t start, size_t end);
    void concat(const ArrayStorage &other) { concat_slice(other, 0, other.size()); }
    void concat_slice(const ArrayStorage &, size_t start, size_t count);
    ArrayStorage slice(size_t offset, size_t count = 0) const;

    class Iterator {
    public:
        Iterator(const ArrayStorage *storage, size_t index)
            : m_storage { storage }
            , m_index { index } { }

        Iterator &operator++() {
            ++m_index;
            return *this;
        }
        Value &operator*() const { return (*m_storage)[m_index]; }
        bool operator!=(const Iterator &other) const {
            return m_storage != other.m_storage || m_index != other.m_index;
        }

    private:
        const ArrayStorage *m_storage;
        size_t m_index;
    };

    Iterator begin() const { return { this, 0 }; }
    Iterator end() const { return { this, m_size }; }

    template <typename Compare>
    void sort(Compare compare) {
        quicksort(0, m_size, compare);
    }

private:
    template <typename Compare>
    void quicksort(size_t start, size_t end, Compare &compare) {
        if (end - start < 2)
            return;
        auto last = end - 1;
        auto pivot = m_data[last];
        auto partition = start;
        for (auto index = start; index < last; ++index) {
            if (compare(m_data[index], pivot)) {
                std::swap(m_data[index], m_data[partition]);
                ++partition;
            }
        }
        std::swap(m_data[last], m_data[partition]);
        quicksort(start, partition, compare);
        quicksort(partition + 1, end, compare);
    }

    size_t m_size { 0 };
    size_t m_capacity { 0 };
    Value *m_data { nullptr };
};

}
