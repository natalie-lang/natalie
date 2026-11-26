#include "natalie.hpp"

using namespace Natalie;

Value init_gc_helpers(Env *env, Value self) { return Value::nil(); }

static void mark_gc_ran(void *) {
    Env env {};
    GlobalEnv::the()->global_set(&env, "$gc_ran"_s, Value::True());
}

static Value create_probe() {
    static char probe_data;
    return void_p_create(&probe_data, mark_gc_ran);
}

void GC_create_probe() {
    create_probe();
}

void GC_create_constant_probe() {
    GlobalEnv::the()->Object()->const_set("GCConstantProbe"_s, create_probe());
}

void GC_remove_constant_probe() {
    GlobalEnv::the()->Object()->remove_const("GCConstantProbe"_s);
}

struct FailedGCDisableScope { };

void GC_check_disabled_scope() {
    auto &heap = Heap::the();
    bool was_enabled = heap.gc_enable();
    Defer restore([&] {
        if (was_enabled)
            heap.gc_enable();
        else
            heap.gc_disable();
    });

    bool caught = false;
    try {
        heap.with_gc_disabled([&] {
            assert(!heap.gc_enabled());
            heap.with_gc_disabled([&] { assert(!heap.gc_enabled()); });
            assert(!heap.gc_enabled());
            throw FailedGCDisableScope {};
        });
    } catch (const FailedGCDisableScope &) {
        caught = true;
    }
    assert(caught && heap.gc_enabled());

    heap.gc_disable();
    heap.with_gc_disabled([&] { heap.gc_enable(); });
    assert(!heap.gc_enabled());
}

struct FailedMark { };

static size_t s_mark_failure_visits = 0;

static void fail_first_mark(Value object, Cell::Visitor &) {
    if (s_mark_failure_visits++ == 0)
        throw FailedMark {};
    void_p_set_pointer(object, reinterpret_cast<void *>(s_mark_failure_visits));
}

void GC_check_failed_mark() {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    auto &heap = Heap::the();
    auto object_class = GlobalEnv::the()->Object();
    auto name = "GCMarkFailureProbe"_s;
    auto probe = heap.with_gc_disabled([&] {
        auto probe = void_p_create(nullptr);
        void_p_set_visit(probe, fail_first_mark);
        object_class->const_set(name, probe);
        return probe;
    });
    Defer remove_probe([&] { object_class->remove_const(name); });
    bool caught = false;
    try {
        heap.collect();
    } catch (const FailedMark &) {
        caught = true;
    }
    assert(caught);
    heap.collect();
    assert(reinterpret_cast<uintptr_t>(void_p_pointer(probe)) > 1);
}
