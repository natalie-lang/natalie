#pragma once

#include <array>
#include <functional>
#include <mutex>
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

#include "natalie/gc/cell.hpp"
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

// The heap lives in src/gc.rs.
extern "C" void *nat_rust_heap_allocate(size_t size) noexcept;
extern "C" bool nat_rust_heap_set_enabled(bool enabled) noexcept;
extern "C" bool nat_rust_heap_gc_enabled() noexcept;
extern "C" void nat_rust_heap_dump(bool only_large) noexcept;
extern "C" bool nat_rust_heap_release_at_exit() noexcept;
extern "C" size_t nat_rust_heap_find_roots(const uintptr_t *words, size_t count, Cell **roots) noexcept;

// Visits every heap cell that a word in [start, end) points to.
// `fake_stack` is the ASan fake stack of the stack being scanned, or null.
void scan_memory(Cell::Visitor &visitor, void *start, void *end, void *fake_stack = nullptr);

}
