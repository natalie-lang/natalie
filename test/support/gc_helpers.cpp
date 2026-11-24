#include "natalie.hpp"

using namespace Natalie;

Value init_gc_helpers(Env *env, Value self) { return Value::nil(); }

static VoidPObject *create_probe() {
    return VoidPObject::create(nullptr, [](auto p) {
        Env env {};
        GlobalEnv::the()->global_set(&env, "$gc_ran"_s, Value::True());
    });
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
