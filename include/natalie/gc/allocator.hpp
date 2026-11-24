#pragma once

#include <memory>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/gc/cell.hpp"
#include "natalie/macros.hpp"

namespace Natalie {

using namespace TM;
struct HeapBlock;

class Allocator {
public:
    NAT_MAKE_NONCOPYABLE(Allocator);

    Allocator(size_t cell_size)
        : m_cell_size { cell_size } { }

    ~Allocator();

    size_t cell_size() const {
        return m_cell_size;
    }

    size_t cell_count_per_block() const;

    size_t total_cells() {
        return m_blocks.count * cell_count_per_block();
    }

    size_t free_cells() const {
        return m_free_cells;
    }

    short int free_cells_percentage() {
        if (m_blocks.count == 0)
            return 0;
        return m_free_cells * 100 / total_cells();
    }

    void *allocate();

    void add_multiple_blocks(int count) {
        for (int i = 0; i < count; ++i)
            add_heap_block();
    }

    void add_blocks_until_percent_free_reached(short int desired) {
        while (free_cells_percentage() < desired)
            add_heap_block();
    }

private:
    friend class Heap;
    friend struct Collection;
    void add_heap_block();

    size_t m_cell_size;
    size_t m_free_cells { 0 };
    // Keep this C ABI layout in sync with BlockRegistry in src/gc.rs.
    struct {
        HeapBlock **by_address { nullptr };
        HeapBlock *first { nullptr };
        size_t count { 0 };
        size_t capacity { 0 };
    } m_blocks;
    void *m_first_free_block { nullptr };
};

}
