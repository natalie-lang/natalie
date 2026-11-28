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

void scan_memory(Cell::Visitor &visitor, void *start, void *end, void *fake_stack) {
    nat_gc_scan_memory(&visitor, start, end, fake_stack);
}

}
