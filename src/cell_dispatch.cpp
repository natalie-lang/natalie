#include "natalie.hpp"
#include "natalie/local_variables.hpp"

namespace Natalie {

// Calls `function` with the cell cast to its concrete class.
template <typename Function>
static decltype(auto) with_concrete_cell(Cell *cell, Function &&function) {
    switch (cell->cell_kind()) {
    case CellKind::Backtrace:
        return function(static_cast<Backtrace *>(cell));
    case CellKind::Block:
        return function(static_cast<Block *>(cell));
    case CellKind::Constant:
        return function(static_cast<Constant *>(cell));
    case CellKind::Env:
        return function(static_cast<Env *>(cell));
    case CellKind::GlobalEnv:
        return function(static_cast<GlobalEnv *>(cell));
    case CellKind::GlobalVariableInfo:
        return function(static_cast<GlobalVariableInfo *>(cell));
    case CellKind::HashKey:
        return function(static_cast<HashKey *>(cell));
    case CellKind::LexicalScope:
        return function(static_cast<LexicalScope *>(cell));
    case CellKind::LocalVariables:
        return function(static_cast<LocalVariables *>(cell));
    case CellKind::Method:
        return function(static_cast<Method *>(cell));
    case CellKind::ThrowCatchException:
        return function(static_cast<ThrowCatchException *>(cell));
    case CellKind::Object:
        break;
    }
    auto *object = static_cast<Object *>(cell);
    switch (object->type()) {
    case ObjectType::Array:
        return function(static_cast<ArrayObject *>(object));
    case ObjectType::Class:
        if (static_cast<ClassObject *>(object)->is_iclass_node())
            return function(static_cast<IClassObject *>(object));
        return function(static_cast<ClassObject *>(object));
    case ObjectType::Fiber:
        return function(static_cast<FiberObject *>(object));
    case ObjectType::Hash:
        return function(static_cast<HashObject *>(object));
    case ObjectType::Module:
        return function(static_cast<ModuleObject *>(object));
    case ObjectType::String:
        return function(static_cast<StringObject *>(object));
    case ObjectType::Symbol:
        return function(static_cast<SymbolObject *>(object));
    case ObjectType::Thread:
        return function(static_cast<ThreadObject *>(object));
    case ObjectType::Collected:
        // A cell that is being constructed or was already destroyed: its
        // memory is zeroed, so it has nothing to visit or release.
        return function(static_cast<Cell *>(object));
    default:
        // Plain objects, and types with no class of their own (Enumerator).
        return function(object);
    }
}

extern "C" Rust::Status nat_rust_trace_object_payload(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" void nat_rust_drop_object_payload(Cell *) noexcept;
extern "C" void *nat_rust_void_p_visit(const Cell *) noexcept;

// Rust lays out these objects itself: an object header followed by a
// payload that Rust traces and releases.
static bool has_rust_payload(const Cell *cell) {
    if (cell->cell_kind() != CellKind::Object)
        return false;
    switch (static_cast<const Object *>(cell)->type()) {
    case ObjectType::Array:
    case ObjectType::BigInt:
    case ObjectType::Binding:
    case ObjectType::EnumeratorArithmeticSequence:
    case ObjectType::Complex:
    case ObjectType::Dir:
    case ObjectType::EncodingConverter:
    case ObjectType::Exception:
    case ObjectType::File:
    case ObjectType::Hash:
    case ObjectType::Io:
    case ObjectType::IoBuffer:
    case ObjectType::MatchData:
    case ObjectType::Method:
    case ObjectType::Proc:
    case ObjectType::Random:
    case ObjectType::Range:
    case ObjectType::Rational:
    case ObjectType::Regexp:
    case ObjectType::String:
    case ObjectType::Symbol:
    case ObjectType::ThreadBacktraceLocation:
    case ObjectType::ThreadGroup:
    case ObjectType::ThreadMutex:
    case ObjectType::Time:
    case ObjectType::UnboundMethod:
    case ObjectType::VoidP:
        return true;
    default:
        return false;
    }
}

extern "C" Rust::Status nat_rust_trace_rust_cell(const Cell *, Cell::Visitor *, bool *handled, std::exception_ptr *, uint64_t *) noexcept;
extern "C" bool nat_rust_drop_rust_cell(Cell *) noexcept;

void cell_visit_children(const Cell *cell, Cell::Visitor &visitor) {
    if (cell->cell_kind() != CellKind::Object) {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        bool handled = false;
        auto status = nat_rust_trace_rust_cell(cell, &visitor, &handled, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
        if (handled)
            return;
    }
    with_concrete_cell(const_cast<Cell *>(cell), [&](auto *concrete) { concrete->visit_children(visitor); });
    if (!has_rust_payload(cell))
        return;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_object_payload(cell, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    if (static_cast<const Object *>(cell)->type() == ObjectType::VoidP) {
        if (auto visit = reinterpret_cast<VoidPVisit>(nat_rust_void_p_visit(cell)))
            visit(Value(const_cast<Object *>(static_cast<const Object *>(cell))), visitor);
    }
}

void cell_destroy(Cell *cell) {
    if (cell->cell_kind() != CellKind::Object && nat_rust_drop_rust_cell(cell))
        return;
    if (has_rust_payload(cell))
        nat_rust_drop_object_payload(cell);
    with_concrete_cell(cell, [](auto *concrete) {
        using Concrete = std::remove_pointer_t<decltype(concrete)>;
        concrete->~Concrete();
    });
}

bool cell_is_collectible(Cell *cell) {
    return with_concrete_cell(cell, [](auto *concrete) { return concrete->is_collectible(); });
}

bool cell_is_large(Cell *cell) {
    return with_concrete_cell(cell, [](auto *concrete) { return concrete->is_large(); });
}

TM::String cell_dbg_inspect(const Cell *cell, int indent) {
    return with_concrete_cell(const_cast<Cell *>(cell), [&](auto *concrete) { return concrete->dbg_inspect(indent); });
}

}
