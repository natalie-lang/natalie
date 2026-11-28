#include <new>
#include <signal.h>
#include <stdexcept>

#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

extern "C" uint64_t nat_rust_boolean_string(size_t) noexcept;

namespace Natalie {

void *Cell::operator new(size_t size) {
    auto *cell = nat_rust_heap_allocate(size);
    if (!cell)
        throw std::bad_alloc {};
    return cell;
}

void Cell::operator delete(void *) {
    // sweep() deletes cells, and this delete will almost never be called by generated code.
    // However, it does get called in one place that I know of... when creating a
    // Regexp, if the syntax is incorrect, an error is raised. Throwing an
    // exception causes C++ to automatically call delete on the in-progress
    // object creation. We can just ignore that and let sweep() clean up the cell later.
}

extern "C" bool nat_rust_push_mark_cell(void *, const Cell *) noexcept;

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
NO_SANITIZE_ADDRESS static void visit_roots_from_asan_fake_stack(Cell::Visitor &visitor, Cell *potential_cell) {
    void *begin_fake_frame = nullptr;
    void *end_fake_frame = nullptr;
    auto fake_stack = __asan_get_current_fake_stack();
    void *real_stack = __asan_addr_is_in_fake_stack(fake_stack, potential_cell, &begin_fake_frame, &end_fake_frame);

    if (!real_stack) return;

    scan_memory(visitor, begin_fake_frame, end_fake_frame);
}
#endif

NO_SANITIZE_ADDRESS static void visit_stack_and_registers(Cell::Visitor &visitor) {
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

extern "C" Rust::Status nat_rust_gc_gather_roots(void *worklist, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        MarkingVisitor visitor;
        visitor.m_worklist = worklist;
        visit_stack_and_registers(visitor);
        visitor.visit(GlobalEnv::the());
        visitor.visit(Value::nil());
        visitor.visit(Value::True());
        visitor.visit(Value::False());
        visitor.visit(tl_current_exception);
        for (auto thread : ThreadObject::list())
            visitor.visit(thread);

        // We don't collect symbols, but they each can have associated objects we do collect.
        SymbolObject::visit_all_symbols(visitor);
        for (size_t index = 0; index < 3; index++) {
            if (auto bits = nat_rust_boolean_string(index))
                visitor.visit(nat_llvm_unpack(bits));
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_visit_marked_cell(void *worklist, const Cell *cell, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        MarkingVisitor visitor;
        visitor.m_worklist = worklist;
        cell_visit_children(cell, visitor);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_sweep_cell_collectible(Cell *cell, bool *collectible, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        *collectible = cell_is_collectible(cell);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_destroy_sweep_cell(Cell *cell) noexcept {
    cell_destroy(cell);
}

extern "C" Rust::Status nat_rust_dump_cell(Cell *cell, bool only_large, bool *printed, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!only_large || cell_is_large(cell)) {
            fprintf(stderr, "%s\n", cell_dbg_inspect(cell).c_str());
            *printed = true;
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

NO_SANITIZE_ADDRESS void scan_memory(Cell::Visitor &visitor, void *start, void *end) {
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
        auto found = nat_rust_heap_find_roots(words, count, roots);
        for (size_t i = 0; i < found; ++i)
            visitor.visit(roots[i]);
    }
}

}
