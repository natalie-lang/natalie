#include "natalie/once_cache.hpp"
#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Rust {

extern "C" OnceCache *nat_rust_try_enter_once_locked(OnceCache **, const void *, uint64_t *, bool *) noexcept;
extern "C" void nat_rust_finish_once_locked(OnceCache *, uint64_t, bool) noexcept;
extern "C" Status nat_rust_trace_once_roots(Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Status nat_rust_acquire_once(Env *env, OnceCache **slot, OnceCache **acquired, bool *present, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return capture_status([&] {
        // Recursion follows the native thread, even across Ruby fiber switches.
        static thread_local char thread;
        auto try_enter = [&] {
            std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
            *acquired = nat_rust_try_enter_once_locked(slot, &thread, payload, present);
            return *acquired != nullptr;
        };
        if (!try_enter()) {
            Defer done_sleeping([] { ThreadObject::set_current_sleeping(false); });
            ThreadObject::set_current_sleeping(true);
            struct timespec request = { 0, 100000 };
            while (!try_enter()) {
                ThreadObject::deliver_current_pending(env, ThreadObject::CheckpointKind::Blocking);
                nanosleep(&request, nullptr);
            }
        }
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_release_once(OnceCache *cache, uint64_t value, bool present) noexcept {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_finish_once_locked(cache, value, present);
}

void visit_once_roots(Cell::Visitor &visitor) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_once_roots(&visitor, &native_exception, &payload);
    unwrap(status, payload, native_exception);
}

}
