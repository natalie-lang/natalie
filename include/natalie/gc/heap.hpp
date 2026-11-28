#pragma once

#include <array>
#include <functional>
#include <mutex>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/gc/marking_visitor.hpp"
#include "natalie/macros.hpp"
#include "tm/defer.hpp"
#include "tm/hashmap.hpp"
#include "tm/vector.hpp"

namespace Natalie {

extern "C" void nat_rust_gc_lock() noexcept;
extern "C" void nat_rust_gc_unlock() noexcept;

// The collector's recursive lock (src/gc_lock.c), usable with std::lock_guard.
struct GcMutex {
    void lock() { nat_rust_gc_lock(); }
    void unlock() { nat_rust_gc_unlock(); }
};

inline GcMutex g_gc_recursive_mutex;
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

    bool gc_enabled() const;
    // Return the previous enabled state.
    bool gc_enable();
    bool gc_disable();

    size_t total_allocations() const;
    void dump(bool only_large = false) const;

    template <typename F>
    auto with_gc_disabled(F func) {
        bool was_enabled = gc_disable();
        Defer restore([&] {
            if (was_enabled)
                gc_enable();
            else
                gc_disable();
        });
        return func();
    }

    bool collect_all_at_exit() const;

    void scan_memory(Cell::Visitor &visitor, void *start, void *end);

private:
    friend struct Collection;

    inline static Heap *s_instance = nullptr;

    Heap();

    void visit_roots_from_asan_fake_stack(Cell::Visitor &, Cell *);
    void visit_roots(Cell::Visitor &);

    void sweep();

    HeapStorage *m_storage;
};

}

extern "C" void GC_disable();
