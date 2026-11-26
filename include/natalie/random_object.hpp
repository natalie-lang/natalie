#pragma once

#include "natalie/class_object.hpp"
#include "natalie/float_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/object.hpp"
#include <random>

#ifdef __linux__
#include <sys/random.h>
#endif

namespace Natalie {

using namespace TM;

struct MersenneTwister;

extern "C" MersenneTwister *nat_rust_random_create(int64_t seed) noexcept;
extern "C" MersenneTwister *nat_rust_random_copy(const MersenneTwister *source) noexcept;
extern "C" void nat_rust_random_drop(MersenneTwister *generator) noexcept;

// Keep in sync with RandomState in src/random_object.rs.
struct RandomState {
    int64_t seed { 0 };
    MersenneTwister *generator { nullptr };
};

extern "C" void nat_rust_random_seed_from_entropy(uint64_t random) noexcept;

class RandomObject : public Object {
    friend struct ObjectLayout;

public:
    static RandomObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject;
    }

    static RandomObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject { klass };
    }

    static RandomObject *create(const RandomObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject { other };
    }

    ~RandomObject() { nat_rust_random_drop(m_state.generator); }

    RandomState *state() { return &m_state; }

    TM::String dbg_inspect(int indent = 0) const {
        return TM::String::format("<Random {h} seed={}>", this, m_state.seed);
    }

private:
    RandomObject()
        : Object { Object::Type::Random, GlobalEnv::the()->Random() } { }

    RandomObject(ClassObject *klass)
        : Object { Object::Type::Random, klass } { }

    RandomObject(const RandomObject &other)
        : Object { other }
        , m_state { other.m_state.seed, nat_rust_random_copy(other.m_state.generator) } { }

    RandomState m_state {};
};

}
