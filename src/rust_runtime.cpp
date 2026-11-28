#include "natalie.hpp"

#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Rust {

extern "C" Status nat_rust_visit_cell(Cell::Visitor *visitor, const Cell *child, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        visitor->visit(child);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_visit_value(Cell::Visitor *visitor, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        visitor->visit(nat_llvm_unpack(bits));
        return Status::Ok;
    },
        native_exception, payload);
}

uint64_t unwrap(Status status, uint64_t payload, const std::exception_ptr &native_exception) {
    switch (status) {
    case Status::Ok:
        return payload;
    case Status::RubyException:
        throw reinterpret_cast<ExceptionObject *>(payload);
    case Status::RubyThrow:
        throw reinterpret_cast<ThrowCatchException *>(payload);
    case Status::NativeException:
        std::rethrow_exception(native_exception);
    }
    std::terminate();
}

// Rethrows a native C++ exception that Rust captured for compiled code,
// which still unwinds C++ exceptions. `slot` is a std::exception_ptr that
// started zeroed.
extern "C" [[noreturn]] void nat_rust_rethrow_native_exception(std::exception_ptr *slot) {
    auto exception = *slot;
    slot->~exception_ptr();
    std::rethrow_exception(exception);
}

// Environment strings use the default internal encoding when one is set.
extern "C" Status nat_rust_set_process_status(Env *env, int pid, int status, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        set_status_object(env, pid, status);
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_gc_lock() noexcept {
    g_gc_recursive_mutex.lock();
}

extern "C" void nat_rust_gc_unlock() noexcept {
    g_gc_recursive_mutex.unlock();
}

extern "C" void nat_rust_gc_reset_lock_after_fork() noexcept {
    new (&g_gc_recursive_mutex) std::recursive_mutex;
}

extern "C" void *nat_rust_heap_allocate(size_t size) noexcept {
    try {
        return Heap::the().allocate(size);
    } catch (const std::bad_alloc &) {
        return nullptr;
    }
}

}
