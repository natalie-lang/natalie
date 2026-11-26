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
    case ObjectType::BigInt:
        return function(static_cast<BigInt *>(object));
    case ObjectType::Binding:
        return function(static_cast<BindingObject *>(object));
    case ObjectType::Class:
        if (static_cast<ClassObject *>(object)->is_iclass_node())
            return function(static_cast<IClassObject *>(object));
        return function(static_cast<ClassObject *>(object));
    case ObjectType::Dir:
        return function(static_cast<DirObject *>(object));
    case ObjectType::Encoding:
        return function(static_cast<EncodingObject *>(object));
    case ObjectType::EncodingConverter:
        return function(static_cast<EncodingConverterObject *>(object));
    case ObjectType::EnumeratorArithmeticSequence:
        return function(static_cast<Enumerator::ArithmeticSequenceObject *>(object));
    case ObjectType::Exception:
        return function(static_cast<ExceptionObject *>(object));
    case ObjectType::Fiber:
        return function(static_cast<FiberObject *>(object));
    case ObjectType::File:
        return function(static_cast<FileObject *>(object));
    case ObjectType::FileStat:
        return function(static_cast<FileStatObject *>(object));
    case ObjectType::Float:
        return function(static_cast<FloatObject *>(object));
    case ObjectType::Hash:
        return function(static_cast<HashObject *>(object));
    case ObjectType::Io:
        return function(static_cast<IoObject *>(object));
    case ObjectType::IoBuffer:
        return function(static_cast<IoBufferObject *>(object));
    case ObjectType::MatchData:
        return function(static_cast<MatchDataObject *>(object));
    case ObjectType::Method:
        return function(static_cast<MethodObject *>(object));
    case ObjectType::Module:
        return function(static_cast<ModuleObject *>(object));
    case ObjectType::Proc:
        return function(static_cast<ProcObject *>(object));
    case ObjectType::Random:
        return function(static_cast<RandomObject *>(object));
    case ObjectType::Range:
        return function(static_cast<RangeObject *>(object));
    case ObjectType::Regexp:
        return function(static_cast<RegexpObject *>(object));
    case ObjectType::String:
        return function(static_cast<StringObject *>(object));
    case ObjectType::Symbol:
        return function(static_cast<SymbolObject *>(object));
    case ObjectType::Thread:
        return function(static_cast<ThreadObject *>(object));
    case ObjectType::ThreadBacktraceLocation:
        return function(static_cast<Thread::Backtrace::LocationObject *>(object));
    case ObjectType::ThreadGroup:
        return function(static_cast<ThreadGroupObject *>(object));
    case ObjectType::ThreadMutex:
        return function(static_cast<Thread::MutexObject *>(object));
    case ObjectType::Time:
        return function(static_cast<TimeObject *>(object));
    case ObjectType::UnboundMethod:
        return function(static_cast<UnboundMethodObject *>(object));
    case ObjectType::VoidP:
        return function(static_cast<VoidPObject *>(object));
    case ObjectType::Collected:
        // A cell that is being constructed or was already destroyed: its
        // memory is zeroed, so it has nothing to visit or release.
        return function(static_cast<Cell *>(object));
    default:
        // Plain objects, and types with no class of their own (Enumerator).
        return function(object);
    }
}

extern "C" Rust::Status nat_rust_trace_complex_object(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_rational_object(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

void cell_visit_children(const Cell *cell, Cell::Visitor &visitor) {
    with_concrete_cell(const_cast<Cell *>(cell), [&](auto *concrete) { concrete->visit_children(visitor); });
    // Rust lays out these objects itself, after the header traced above.
    if (cell->cell_kind() != CellKind::Object)
        return;
    using TracePayload = Rust::Status (*)(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
    TracePayload trace = nullptr;
    switch (static_cast<const Object *>(cell)->type()) {
    case ObjectType::Complex:
        trace = nat_rust_trace_complex_object;
        break;
    case ObjectType::Rational:
        trace = nat_rust_trace_rational_object;
        break;
    default:
        return;
    }
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = trace(cell, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

void cell_destroy(Cell *cell) {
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
