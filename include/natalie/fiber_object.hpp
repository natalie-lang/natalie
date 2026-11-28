#pragma once

#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <sys/mman.h>

#include "minicoro/minicoro.h"

#include "natalie/array_object.hpp"
#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/gc.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/symbol_object.hpp"
#include "natalie/thread_object.hpp"

namespace Natalie {

namespace Rust {
    struct InstanceEvalScope;
    struct ModuleEvalScope;
}

struct RecursionFrame;

// Fibers live in src/fiber_object.rs; this is a handle to one.
class FiberObject : public Object {
public:
    FiberObject() = delete;
};

extern "C" FiberObject *nat_rust_create_main_fiber(ThreadObject *thread, void *start_of_stack) noexcept;
extern "C" void nat_rust_attach_main_fiber(FiberObject *fiber, ThreadObject *thread, void *start_of_stack) noexcept;
extern "C" void *nat_rust_fiber_fake_stack(FiberObject *fiber) noexcept;
extern "C" Rust::InstanceEvalScope *nat_rust_current_instance_eval_scope() noexcept;

}
