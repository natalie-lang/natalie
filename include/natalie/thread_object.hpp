#pragma once

#include "natalie/object.hpp"

namespace Natalie {

// Threads live in src/thread_object.rs; this is a handle to one.
class ThreadObject : public Object {
public:
    ThreadObject() = delete;
};

// The Ruby Thread running on this native thread (src/thread_locals.c).
extern "C" ThreadObject *nat_rust_thread_current() noexcept;
extern "C" void nat_rust_set_thread_current(ThreadObject *) noexcept;
extern "C" void *nat_rust_thread_start_of_stack() noexcept;

}
