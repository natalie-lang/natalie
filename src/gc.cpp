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
extern "C" void nat_rust_clear_cell_mark(bool *) noexcept;

size_t Cell::mark_offset() {
    // Cell is polymorphic. Measure its member offset on a live base object.
    Cell cell;
    return reinterpret_cast<uintptr_t>(&cell.m_marked) - reinterpret_cast<uintptr_t>(&cell);
}

void Cell::unmark() const {
    nat_rust_clear_cell_mark(&m_marked);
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

struct Collection {
    Heap &heap;
    MarkingVisitor visitor;
    NativeProfilerEvent *collect_profiler_event = nullptr;
    NativeProfilerEvent *mark_profiler_event = nullptr;

    void gather_roots(void *worklist);
    void clear_marks() {
        for (auto allocator : heap.m_allocators)
            allocator->unmark_all_cells_in_all_blocks();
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

void Heap::collect() {
    // Only collect on the main thread for now.
    if (!ThreadObject::current()->is_main()) {
#ifdef NAT_GC_PRINT_STATS
        printf("GC::collect() called but not on main thread... m_free_cells=%zu m_total_cells=%zu (%zu pct)\n", m_allocation.free_cells, m_allocation.total_cells, m_allocation.total_cells ? m_allocation.free_cells * 100 / m_allocation.total_cells : 0);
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

// Keep these layouts in sync with the sweep descriptors in src/gc.rs.
struct SweepAllocator {
    Allocator *allocator;
    const void *registry;
};

struct SweepLayout {
    size_t slots_offset;
    size_t memory_offset;
    size_t next_block_offset;
    size_t mark_offset;
};

struct SweepStats {
    size_t live;
    size_t dead;
};

extern "C" Rust::Status nat_rust_sweep_heap(const SweepAllocator *, size_t, const SweepLayout *, void *, SweepStats *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_sweep_cell_collectible(Cell *cell, bool *collectible, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *collectible = cell->is_collectible();
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_reclaim_sweep_cell(Allocator *allocator, HeapBlock *block, Cell *cell, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        bool had_free = block->has_free();
        block->return_cell_to_free_list(cell);
        if (!had_free)
            allocator->add_free_block(block);
        return Rust::Status::Ok;
    },
        native_exception, payload);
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

    std::array<SweepAllocator, std::tuple_size_v<decltype(m_allocators)>> allocators;
    for (size_t i = 0; i < m_allocators.size(); ++i)
        allocators[i] = { m_allocators[i], &m_allocators[i]->m_blocks };
    SweepLayout layout {
        offsetof(HeapBlock, m_slots),
        offsetof(HeapBlock, m_memory),
        offsetof(HeapBlock, m_next_registered_block),
        Cell::mark_offset(),
    };
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_sweep_heap(allocators.data(), allocators.size(), &layout, &m_allocation, stats, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);

#ifdef NAT_GC_PRINT_STATS
    printf("GC sweep complete. Live objects: %zu (%zu bytes); Dead objects: %zu (%zu bytes)\n", totals.live, totals.live * sizeof(Cell), totals.dead, totals.dead * sizeof(Cell));
#endif
}

extern "C" size_t nat_rust_heap_size_class(size_t) noexcept;
// Keep these tags in sync with AllocationAction in src/gc.rs.
enum class AllocationAction : uint8_t {
    None,
    Collect,
    CollectAndReset,
};
extern "C" AllocationAction nat_rust_prepare_heap_allocation(void *, bool, bool) noexcept;
extern "C" void nat_rust_finish_heap_allocation_check(void *) noexcept;
extern "C" void nat_rust_heap_block_added(void *, size_t) noexcept;

Allocator &Heap::find_allocator_of_size(size_t size) {
    auto index = nat_rust_heap_size_class(size);
    if (index < m_allocators.size())
        return *m_allocators[index];
    fprintf(stderr, "No allocator found for size %zu\n", size);
    NAT_UNREACHABLE();
}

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

    auto &allocator = find_allocator_of_size(size);
    if (allocator.total_cells() == 0)
        allocator.add_multiple_blocks(initial_blocks_per_allocator);

#ifdef NAT_GC_DEBUG_ALWAYS_COLLECT
    constexpr bool always_collect = true;
#else
    constexpr bool always_collect = false;
#endif
    auto action = nat_rust_prepare_heap_allocation(&m_allocation, m_gc_enabled, always_collect);
    if (action != AllocationAction::None)
        collect();
    if (action == AllocationAction::CollectAndReset)
        nat_rust_finish_heap_allocation_check(&m_allocation);

    return allocator.allocate();
}

extern "C" bool nat_rust_link_free_block(void **, void *) noexcept;
extern "C" Cell *nat_rust_allocate_from_free_block(void **, void *) noexcept;

void Allocator::add_free_block(HeapBlock *block) {
    if (nat_rust_link_free_block(&m_first_free_block, &block->m_slots))
        m_free_cells += block->free_count();
}

void *Allocator::allocate() {
    if (!m_first_free_block)
        add_heap_block();
    auto cell = nat_rust_allocate_from_free_block(&m_first_free_block, &Heap::the().m_allocation);
    assert(cell);
    new (cell) Cell();
    --m_free_cells;
    return cell;
}

extern "C" void *nat_rust_allocate_block_memory(size_t) noexcept;
extern "C" bool nat_rust_register_heap_block(void *, HeapBlock *, HeapBlock **) noexcept;
extern "C" void nat_rust_drop_block_registry(void *) noexcept;

Allocator::~Allocator() {
    auto block = first_block();
    while (block) {
        auto next = block->next_registered_block();
        block->~HeapBlock();
        free(block);
        block = next;
    }
    nat_rust_drop_block_registry(&m_blocks);
}

void Allocator::add_heap_block() {
    auto memory = nat_rust_allocate_block_memory(HEAP_BLOCK_SIZE);
    if (!memory)
        throw std::bad_alloc {};
    auto block = new (memory) HeapBlock(m_cell_size);
    if (!nat_rust_register_heap_block(&m_blocks, block, &block->m_next_registered_block)) {
        block->~HeapBlock();
        free(block);
        throw std::bad_alloc {};
    }
    add_free_block(block);
    m_free_cells += cell_count_per_block();
    auto &heap = Heap::the();
    nat_rust_heap_block_added(&heap.m_allocation, cell_count_per_block());
    heap.m_lowest_pointer_address = std::min(heap.m_lowest_pointer_address, reinterpret_cast<uintptr_t>(block));
    heap.m_highest_pointer_address = std::max(heap.m_highest_pointer_address, reinterpret_cast<uintptr_t>(block) + HEAP_BLOCK_SIZE);
}

void Heap::return_cell_to_free_list(Cell *cell) {
    auto *block = HeapBlock::from_cell(cell);
    block->return_cell_to_free_list(cell);
}

size_t Heap::total_allocations() const {
    size_t count = 0;
    for (auto allocator : m_allocators) {
        for (auto block = allocator->first_block(); block; block = block->next_registered_block()) {
            count += block->used_count();
        }
    }
    return count;
}

void Heap::dump(bool only_large) const {
    nat_int_t allocation_count = 0;
    for (auto allocator : m_allocators) {
        for (auto block = allocator->first_block(); block; block = block->next_registered_block()) {
            for (auto cell : *block) {
                if (only_large && !cell->is_large())
                    continue;
                fprintf(stderr, "%s\n", cell->dbg_inspect().c_str());
                allocation_count++;
            }
        }
    }
    fprintf(stderr, "Total allocations: %lld\n", allocation_count);
}

// Keep this layout in sync with RootScan in src/gc.rs.
struct RootScan {
    const void *registries[5];
    uintptr_t lowest_address;
    uintptr_t highest_address;
    uintptr_t block_mask;
    size_t slots_offset;
    size_t memory_offset;
};

extern "C" size_t nat_rust_find_roots(const RootScan *, const uintptr_t *, size_t, Cell **) noexcept;

RootScan Heap::root_scan() const {
    RootScan scan {
        {},
        m_lowest_pointer_address,
        m_highest_pointer_address,
        HEAP_BLOCK_MASK,
        offsetof(HeapBlock, m_slots),
        offsetof(HeapBlock, m_memory),
    };
    for (size_t i = 0; i < m_allocators.size(); ++i)
        scan.registries[i] = &m_allocators[i]->m_blocks;
    return scan;
}

NO_SANITIZE_ADDRESS void Heap::scan_memory(Cell::Visitor &visitor, void *start, void *end) {
    constexpr size_t batch_size = 64;
    uintptr_t words[batch_size];
    Cell *roots[batch_size];
    auto scan = root_scan();
    auto ptr = static_cast<const std::byte *>(start);
    auto limit = static_cast<const std::byte *>(end);
    // Copy raw stack and register words here, then let Rust inspect the batch.
    while (ptr < limit) {
        size_t count = 0;
        while (count < batch_size && ptr < limit) {
            words[count++] = *reinterpret_cast<const uintptr_t *>(ptr); // NOLINT
            ptr += sizeof(uintptr_t);
        }
        auto found = nat_rust_find_roots(&scan, words, count, roots);
        for (size_t i = 0; i < found; ++i)
            visitor.visit(roots[i]);
    }
}

NO_SANITIZE_ADDRESS void Heap::scan_memory(Cell::Visitor &visitor, void *start, void *end, std::function<void(Cell *)> fn) {
    auto scan = root_scan();
    for (auto ptr = static_cast<const std::byte *>(start); ptr < end; ptr += sizeof(uintptr_t)) {
        auto word = *reinterpret_cast<const uintptr_t *>(ptr); // NOLINT
        if (!word)
            continue;
        fn(reinterpret_cast<Cell *>(word)); // ASan checks the fake stack before filtering.
        Cell *root;
        if (nat_rust_find_roots(&scan, &word, 1, &root))
            visitor.visit(root);
    }
}

extern "C" void nat_rust_init_block_slots(void *, char *, size_t, size_t, size_t) noexcept;
extern "C" size_t nat_rust_begin_release_slot(void *, const char *, const Cell *) noexcept;
extern "C" void nat_rust_finish_release_slot(void *, Cell *, size_t) noexcept;
extern "C" size_t nat_rust_next_occupied_slot(const void *, size_t) noexcept;

HeapBlock::HeapBlock(size_t size) {
    auto memory_size = HEAP_BLOCK_SIZE - sizeof(HeapBlock);
    nat_rust_init_block_slots(&m_slots, m_memory, memory_size, size, memory_size / size);
}

size_t HeapBlock::next_used_index_from(size_t index) const {
    return nat_rust_next_occupied_slot(&m_slots, index);
}

void HeapBlock::return_cell_to_free_list(const Cell *cell) {
    auto index = nat_rust_begin_release_slot(&m_slots, m_memory, cell);
    assert(index < total_count());
    cell->~Cell();
    nat_rust_finish_release_slot(&m_slots, cell_from_index(index), index);
}
}
