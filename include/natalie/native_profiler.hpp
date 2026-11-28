#pragma once

#include <stddef.h>
#include <stdint.h>

namespace Natalie {

// The --profile-app recorder lives in src/native_profiler.rs.
enum class NativeProfilerEventKind : uint8_t {
    Send,
    PublicSend,
    Gc,
    Allocate,
};

extern "C" void nat_rust_profiler_enable() noexcept;
extern "C" bool nat_rust_profiler_enabled() noexcept;
extern "C" int64_t nat_rust_profiler_now() noexcept;
extern "C" void nat_rust_profiler_push(NativeProfilerEventKind, const char *name, int64_t start, int64_t end) noexcept;
extern "C" void nat_rust_profiler_record_send(NativeProfilerEventKind, uint64_t receiver, uint64_t name, const uint64_t *args, size_t count, int64_t start) noexcept;
extern "C" void nat_rust_profiler_dump() noexcept;
extern "C" void nat_rust_profiler_free() noexcept;

}
