#include <new>
#include <signal.h>
#include <stdexcept>

#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

extern "C" void GC_disable() {
    Natalie::Heap::the().gc_disable();
}

namespace Natalie {

std::recursive_mutex g_gc_recursive_mutex;

extern "C" HeapStorage *nat_rust_create_heap_storage(size_t) noexcept;
extern "C" void nat_rust_drop_heap_storage(HeapStorage *) noexcept;

Heap::Heap()
    : m_storage { nat_rust_create_heap_storage(alignof(Cell)) } {
    if (!m_storage)
        throw std::bad_alloc {};
}

Heap::~Heap() {
    std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);
    nat_rust_drop_heap_storage(m_storage);
}

extern "C" bool nat_rust_gc_enabled(const HeapStorage *) noexcept;
extern "C" bool nat_rust_set_gc_enabled(HeapStorage *, bool) noexcept;
extern "C" bool nat_rust_collect_all_at_exit(const HeapStorage *) noexcept;
extern "C" void nat_rust_set_collect_all_at_exit(HeapStorage *, bool) noexcept;

bool Heap::gc_enabled() const {
    return nat_rust_gc_enabled(m_storage);
}

bool Heap::gc_enable() {
#ifdef NAT_GC_DISABLE
    return false;
#else
    return nat_rust_set_gc_enabled(m_storage, true);
#endif
}

bool Heap::gc_disable() {
    return nat_rust_set_gc_enabled(m_storage, false);
}

bool Heap::collect_all_at_exit() const {
    return nat_rust_collect_all_at_exit(m_storage);
}

void Heap::set_collect_all_at_exit(bool collect) {
    nat_rust_set_collect_all_at_exit(m_storage, collect);
}

void *Cell::operator new(size_t size) {
    return Heap::the().allocate(size);
}

void Cell::operator delete(void *) {
    // sweep() deletes cells, and this delete will almost never be called by generated code.
    // However, it does get called in one place that I know of... when creating a
    // RegexpObject, if the syntax is incorrect, an error is raised. Throwing an
    // exception causes C++ to automatically call delete on the in-progress
    // object creation. We can just ignore that and let sweep() clean up the cell later.
}

extern "C" bool nat_rust_push_mark_cell(void *, const Cell *) noexcept;

size_t Cell::mark_offset() {
    // Cell is polymorphic. Measure its member offset on a live base object.
    Cell cell;
    return reinterpret_cast<uintptr_t>(&cell.m_marked) - reinterpret_cast<uintptr_t>(&cell);
}

void MarkingVisitor::visit(const Value val) {
    if (val.is_pointer())
        visit(val.pointer());
}

void MarkingVisitor::visit(const Cell *cell) {
    if (!cell) return;
    if (!nat_rust_push_mark_cell(m_worklist, cell))
        throw std::bad_alloc {};
}

#ifdef __SANITIZE_ADDRESS__
NO_SANITIZE_ADDRESS void Heap::visit_roots_from_asan_fake_stack(Cell::Visitor &visitor, Cell *potential_cell) {
    void *begin_fake_frame = nullptr;
    void *end_fake_frame = nullptr;
    auto fake_stack = __asan_get_current_fake_stack();
    void *real_stack = __asan_addr_is_in_fake_stack(fake_stack, potential_cell, &begin_fake_frame, &end_fake_frame);

    if (!real_stack) return;

    scan_memory(visitor, begin_fake_frame, end_fake_frame);
}
#else
void Heap::visit_roots_from_asan_fake_stack(Cell::Visitor &visitor, Cell *potential_cell) { }
#endif

NO_SANITIZE_ADDRESS void Heap::visit_roots(Cell::Visitor &visitor) {
    void *dummy;
    void *end_of_stack = &dummy;

    // step over stack, saving potential pointers
    auto start_of_stack = ThreadObject::current()->start_of_stack();
    assert(start_of_stack > end_of_stack);
#ifdef __SANITIZE_ADDRESS__
    scan_memory(visitor, end_of_stack, start_of_stack, [&](Cell *potential_cell) {
        visit_roots_from_asan_fake_stack(visitor, potential_cell);
    });
#else
    scan_memory(visitor, end_of_stack, start_of_stack);
#endif

    // step over any registers, saving potential pointers
    jmp_buf jump_buf;
    setjmp(jump_buf);
    auto start = reinterpret_cast<std::byte *>(jump_buf);
    scan_memory(visitor, start, start + sizeof(jump_buf));
}

extern "C" void nat_rust_clear_heap_marks(const HeapStorage *, size_t) noexcept;

struct Collection {
    Heap &heap;
    MarkingVisitor visitor;
    NativeProfilerEvent *collect_profiler_event = nullptr;
    NativeProfilerEvent *mark_profiler_event = nullptr;

    void gather_roots(void *worklist);
    void clear_marks() {
        nat_rust_clear_heap_marks(heap.m_storage, Cell::mark_offset());
    }
    void sweep() { heap.sweep(); }

    ~Collection() {
        if (collect_profiler_event)
            NativeProfiler::the()->push(collect_profiler_event->end_now());
        if (mark_profiler_event)
            NativeProfiler::the()->push(mark_profiler_event);
    }
};

void Collection::gather_roots(void *worklist) {
    visitor.m_worklist = worklist;
    static auto is_profiled = NativeProfiler::the()->enabled();
    if (is_profiled) {
        collect_profiler_event = NativeProfilerEvent::named(NativeProfilerEvent::Type::GC, "GC_Collect")->start_now();
        mark_profiler_event = NativeProfilerEvent::named(NativeProfilerEvent::Type::GC, "GC_Mark")->start_now();
    }

    heap.visit_roots(visitor);
    visitor.visit(GlobalEnv::the());
    visitor.visit(Value::nil());
    visitor.visit(Value::True());
    visitor.visit(Value::False());
    visitor.visit(tl_current_exception);
    for (auto thread : ThreadObject::list())
        visitor.visit(thread);

    // We don't collect symbols, but they each can have associated objects we do collect.
    SymbolObject::visit_all_symbols(visitor);
    NilMethods::visit_string(visitor);
    TrueMethods::visit_string(visitor);
    FalseMethods::visit_string(visitor);

    if (mark_profiler_event)
        mark_profiler_event->end_now();
}

extern "C" Rust::Status nat_rust_run_gc_cycle(Collection *, size_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_gc_pause_threads(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        ThreadObject::stop_the_world_and_save_context();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_gc_resume_threads(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        ThreadObject::wake_up_the_world();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_gc_gather_roots(Collection *collection, void *worklist, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        collection->gather_roots(worklist);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_visit_marked_cell(Collection *collection, const Cell *cell, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        cell->visit_children(collection->visitor);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_gc_clear_marks(Collection *collection) noexcept {
    collection->clear_marks();
}

extern "C" Rust::Status nat_rust_gc_sweep(Collection *collection, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        collection->sweep();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_heap_counts(const HeapStorage *, size_t *, size_t *) noexcept;

void Heap::collect() {
    // Only collect on the main thread for now.
    if (!ThreadObject::current()->is_main()) {
#ifdef NAT_GC_PRINT_STATS
        std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);
        size_t free_cells, total_cells;
        nat_rust_heap_counts(m_storage, &free_cells, &total_cells);
        printf("GC::collect() called but not on main thread... m_free_cells=%zu m_total_cells=%zu (%zu pct)\n", free_cells, total_cells, total_cells ? free_cells * 100 / total_cells : 0);
#endif
        return;
    }

    std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);
    Collection collection { *this, {} };
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_run_gc_cycle(&collection, Cell::mark_offset(), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

// Keep this layout in sync with SweepStats in src/gc.rs.
struct SweepStats {
    size_t live;
    size_t dead;
};

extern "C" Rust::Status nat_rust_sweep_heap(HeapStorage *, size_t, SweepStats *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_sweep_cell_collectible(Cell *cell, bool *collectible, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *collectible = cell->is_collectible();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_destroy_sweep_cell(Cell *cell) noexcept {
    cell->~Cell();
}

void Heap::sweep() {
    static auto is_profiled = NativeProfiler::the()->enabled();
    NativeProfilerEvent *profiler_event = nullptr;
    if (is_profiled)
        profiler_event = NativeProfilerEvent::named(NativeProfilerEvent::Type::GC, "GC_Sweep")->start_now();
    Defer log_event([&]() {
        if (is_profiled)
            NativeProfiler::the()->push(profiler_event->end_now());
    });

#ifdef NAT_GC_PRINT_STATS
    SweepStats totals {};
    auto stats = &totals;
#else
    SweepStats *stats = nullptr;
#endif

    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_sweep_heap(m_storage, Cell::mark_offset(), stats, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);

#ifdef NAT_GC_PRINT_STATS
    printf("GC sweep complete. Live objects: %zu (%zu bytes); Dead objects: %zu (%zu bytes)\n", totals.live, totals.live * sizeof(Cell), totals.dead, totals.dead * sizeof(Cell));
#endif
}

// Keep these tags in sync with AllocationAction in src/gc.rs.
enum class AllocationAction : uint8_t {
    None,
    Collect,
    CollectAndReset,
    UnsupportedSize,
    OutOfMemory,
};
extern "C" AllocationAction nat_rust_prepare_heap_allocation(HeapStorage *, size_t, bool) noexcept;
extern "C" void nat_rust_finish_heap_allocation_check(HeapStorage *) noexcept;
extern "C" Cell *nat_rust_take_heap_slot(HeapStorage *, size_t) noexcept;

void *Heap::allocate(size_t size) {
    std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);

    static auto is_profiled = NativeProfiler::the()->enabled();
    NativeProfilerEvent *profiler_event = nullptr;
    if (is_profiled)
        profiler_event = NativeProfilerEvent::named(NativeProfilerEvent::Type::ALLOCATE, "Allocate")->start_now();
    Defer log_event([&]() {
        if (is_profiled)
            NativeProfiler::the()->push(profiler_event->end_now());
    });

#ifdef NAT_GC_DEBUG_ALWAYS_COLLECT
    constexpr bool always_collect = true;
#else
    constexpr bool always_collect = false;
#endif
    auto action = nat_rust_prepare_heap_allocation(m_storage, size, always_collect);
    if (action == AllocationAction::UnsupportedSize) {
        fprintf(stderr, "No allocator found for size %zu\n", size);
        NAT_UNREACHABLE();
    }
    if (action == AllocationAction::OutOfMemory)
        throw std::bad_alloc {};
    if (action != AllocationAction::None)
        collect();
    if (action == AllocationAction::CollectAndReset)
        nat_rust_finish_heap_allocation_check(m_storage);

    auto cell = nat_rust_take_heap_slot(m_storage, size);
    if (!cell)
        throw std::bad_alloc {};
    new (cell) Cell();
    return cell;
}

extern "C" size_t nat_rust_heap_used_cells(const HeapStorage *) noexcept;
extern "C" Rust::Status nat_rust_dump_heap(const HeapStorage *, bool, int64_t *, std::exception_ptr *, uint64_t *) noexcept;

size_t Heap::total_allocations() const {
    std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);
    return nat_rust_heap_used_cells(m_storage);
}

extern "C" Rust::Status nat_rust_dump_cell(Cell *cell, bool only_large, bool *printed, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!only_large || cell->is_large()) {
            fprintf(stderr, "%s\n", cell->dbg_inspect().c_str());
            *printed = true;
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

void Heap::dump(bool only_large) const {
    std::lock_guard<std::recursive_mutex> gc_lock(g_gc_recursive_mutex);
    int64_t allocation_count = 0;
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_dump_heap(m_storage, only_large, &allocation_count, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    fprintf(stderr, "Total allocations: %lld\n", static_cast<long long>(allocation_count));
}

extern "C" size_t nat_rust_find_roots(const HeapStorage *, const uintptr_t *, size_t, Cell **) noexcept;

NO_SANITIZE_ADDRESS void Heap::scan_memory(Cell::Visitor &visitor, void *start, void *end) {
    constexpr size_t batch_size = 64;
    uintptr_t words[batch_size];
    Cell *roots[batch_size];
    auto ptr = static_cast<const std::byte *>(start);
    auto limit = static_cast<const std::byte *>(end);
    // Copy raw stack and register words here, then let Rust inspect the batch.
    while (ptr < limit) {
        size_t count = 0;
        while (count < batch_size && ptr < limit) {
            words[count++] = *reinterpret_cast<const uintptr_t *>(ptr); // NOLINT
            ptr += sizeof(uintptr_t);
        }
        auto found = nat_rust_find_roots(m_storage, words, count, roots);
        for (size_t i = 0; i < found; ++i)
            visitor.visit(roots[i]);
    }
}

NO_SANITIZE_ADDRESS void Heap::scan_memory(Cell::Visitor &visitor, void *start, void *end, std::function<void(Cell *)> fn) {
    for (auto ptr = static_cast<const std::byte *>(start); ptr < end; ptr += sizeof(uintptr_t)) {
        auto word = *reinterpret_cast<const uintptr_t *>(ptr); // NOLINT
        if (!word)
            continue;
        fn(reinterpret_cast<Cell *>(word)); // ASan checks the fake stack before filtering.
        Cell *root;
        if (nat_rust_find_roots(m_storage, &word, 1, &root))
            visitor.visit(root);
    }
}

}
