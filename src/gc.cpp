#include <new>
#include <signal.h>
#include <stdexcept>

#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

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
extern "C" void nat_gc_scan_memory(void *visitor, const void *start, const void *end, void *fake_stack) noexcept;

void Cell::Visitor::visit(const Value val) {
    if (val.is_pointer())
        visit(val.pointer());
}

void Cell::Visitor::visit(const Cell *cell) {
    if (!cell) return;
    if (!nat_rust_push_mark_cell(m_worklist, cell))
        throw std::bad_alloc {};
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

extern "C" Rust::Status nat_rust_visit_marked_cell(Cell::Visitor *visitor, const Cell *cell, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        cell_visit_children(cell, *visitor);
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

void scan_memory(Cell::Visitor &visitor, void *start, void *end, void *fake_stack) {
    nat_gc_scan_memory(&visitor, start, end, fake_stack);
}

}
