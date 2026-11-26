#include "natalie.hpp"
#include "natalie/args.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_gc_validate_start(Env *env, const Args *args, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args->ensure_argc_is(env, 0, /*has_keywords=*/true);
        if (args->has_keyword_hash())
            args->check_keyword_args(env, {}, { "full_mark"_s, "immediate_mark"_s, "immediate_sweep"_s }, Args::KeywordRestType::None);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_gc_collect_explicit(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([] {
#ifndef NAT_GC_DISABLE
        Heap::the().collect();
#endif
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" bool nat_rust_heap_set_enabled(bool enabled) noexcept {
    return enabled ? Heap::the().gc_enable() : Heap::the().gc_disable();
}

extern "C" void nat_rust_heap_dump() noexcept {
    Heap::the().dump();
}

extern "C" size_t nat_rust_heap_total_allocations() noexcept {
    return Heap::the().total_allocations();
}

}
