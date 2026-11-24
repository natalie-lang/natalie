#pragma once

#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/gc/cell.hpp"
#include "natalie/macros.hpp"

namespace Natalie {

constexpr const size_t HEAP_BLOCK_SIZE = 32 * 1024;
constexpr const size_t HEAP_BLOCK_MASK = ~(HEAP_BLOCK_SIZE - 1);
constexpr const size_t HEAP_CELL_COUNT_MAX = HEAP_BLOCK_SIZE / 64; // 64 bytes is the smallest cell we will allocate

class HeapBlock {
public:
    NAT_MAKE_NONCOPYABLE(HeapBlock);

    HeapBlock(size_t size);

    ~HeapBlock() {
        for (auto cell : *this) {
            return_cell_to_free_list(cell);
        }
    }

    // returns a pointer to a *potential* block (you still have to check it!)
    static HeapBlock *from_cell(const Cell *cell) {
        return reinterpret_cast<HeapBlock *>((intptr_t)cell & HEAP_BLOCK_MASK);
    }

    Cell *cell_from_index(size_t index) {
        void *cell = &m_memory[index * m_slots.cell_size];
        return static_cast<Cell *>(cell);
    }

    // returns true if the supposed Cell* belongs to this block and it's in use
    bool is_my_cell_and_in_use(const Cell *cell) const;

    bool has_free() const {
        return free_count() > 0;
    }

    void return_cell_to_free_list(const Cell *cell);

    size_t free_count() const { return m_slots.free_count; }
    size_t total_count() const { return m_slots.total_count; }
    size_t used_count() const { return total_count() - free_count(); }
    HeapBlock *next_registered_block() const { return m_next_registered_block; }

    class iterator {
    public:
        iterator(HeapBlock *block, size_t index)
            : m_block { block }
            , m_index { index } {
            m_ptr = m_block->cell_from_index(m_index);
        }

        iterator operator++() {
            m_index = m_block->next_used_index_from(m_index + 1);
            m_ptr = m_block->cell_from_index(m_index);
            return *this;
        }

        iterator operator++(int _) {
            iterator i = *this;
            m_index = m_block->next_used_index_from(m_index + 1);
            m_ptr = m_block->cell_from_index(m_index);
            return i;
        }

        Cell *&operator*() {
            return m_ptr;
        }

        friend bool operator==(const iterator &i1, const iterator &i2) {
            return i1.m_block == i2.m_block && i1.m_index == i2.m_index;
        }

        friend bool operator!=(const iterator &i1, const iterator &i2) {
            return i1.m_block != i2.m_block || i1.m_index != i2.m_index;
        }

    private:
        // cannot be heap-allocated, because the GC is not aware of it.
        void *operator new(size_t size) = delete;

        HeapBlock *m_block;
        Cell *m_ptr { nullptr };
        size_t m_index { 0 };
    };

    iterator begin() {
        auto index = next_used_index_from(0);
        return iterator { this, index };
    }

    iterator end() {
        return iterator { this, total_count() };
    }

    void unmark_all_cells() {
        for (auto cell : *this) {
            cell->unmark();
        }
    }

private:
    friend class Allocator;
    friend class Heap;

    size_t next_used_index_from(size_t index) const;

    // Keep this C ABI layout in sync with BlockSlots in src/gc.rs.
    struct {
        void *next_free_block;
        void *free_list;
        size_t cell_size;
        size_t total_count;
        size_t free_count;
        bool on_free_list;
        bool occupied[HEAP_CELL_COUNT_MAX];
    } m_slots;
    HeapBlock *m_next_registered_block { nullptr };
    alignas(Cell) char m_memory[];
};

}
