#include "natalie/gc_module.hpp"
#include "natalie/args.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

bool GCModule::disable() {
    return !Heap::the().gc_disable();
}

bool GCModule::enable() {
    return !Heap::the().gc_enable();
}

Value GCModule::dump() {
    Heap::the().dump();
    return Value::nil();
}

extern "C" Rust::Status nat_rust_gc_start(Env *, const Args *, std::exception_ptr *, uint64_t *) noexcept;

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

Value GCModule::start(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_gc_start(env, &args, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return Value::nil();
}

}
