#pragma once

#include <array>
#include <functional>
#include <mutex>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/gc/marking_visitor.hpp"
#include "natalie/macros.hpp"
#include "tm/hashmap.hpp"
#include "tm/vector.hpp"

namespace Natalie {

extern std::recursive_mutex g_gc_recursive_mutex;
struct Collection;
struct HeapStorage;

using namespace TM;

class Heap {
public:
    NAT_MAKE_NONCOPYABLE(Heap);

    static Heap &the() {
        if (s_instance)
            return *s_instance;
        s_instance = new Heap();
        return *s_instance;
    }

    ~Heap();

    void *allocate(size_t size);

    void collect();

    bool gc_enabled() const { return m_gc_enabled; }

    void gc_enable() {
#ifndef NAT_GC_DISABLE
        m_gc_enabled = true;
#endif
    }

    void gc_disable() {
        m_gc_enabled = false;
    }

    size_t total_allocations() const;
    void dump(bool only_large = false) const;

    template <typename F>
    auto with_gc_disabled(F func) {
        bool was_enabled = m_gc_enabled;
        m_gc_enabled = false;
        auto result = func();
        if (was_enabled)
            m_gc_enabled = true;
        return result;
    }

    bool collect_all_at_exit() const { return m_collect_all_at_exit; }
    void set_collect_all_at_exit(bool collect) { m_collect_all_at_exit = collect; }

    void scan_memory(Cell::Visitor &visitor, void *start, void *end);
    void scan_memory(Cell::Visitor &visitor, void *start, void *end, std::function<void(Cell *)> fn);

private:
    friend struct Collection;

    inline static Heap *s_instance = nullptr;

    Heap();

    void visit_roots_from_asan_fake_stack(Cell::Visitor &, Cell *);
    void visit_roots(Cell::Visitor &);

    void sweep();

    HeapStorage *m_storage;
    bool m_gc_enabled { false };
    bool m_collect_all_at_exit { false };
};

}

extern "C" void GC_disable();
