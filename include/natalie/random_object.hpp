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

class RandomObject : public Object {
public:
    static RandomObject *create() {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject();
    }

    static RandomObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject(klass);
    }

    static RandomObject *create(const RandomObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new RandomObject(other);
    }

    ~RandomObject() { nat_rust_random_drop(m_generator); }

    Value initialize(Env *, Optional<Value> = {});

    Value bytes(Env *, Value);
    Value rand(Env *, Optional<Value>);
    Value seed() const { return Value::integer(m_seed); }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<Random {h} seed={}>", this, m_seed);
    }

    static Value new_seed(Env *env) {
        return Value::integer(std::random_device()());
    }

    static Value srand(Env *env, Optional<Value> seed_arg) {
        auto seed = seed_arg.value_or([&env]() { return new_seed(env); });
        auto default_random = GlobalEnv::the()->Random()->const_fetch("DEFAULT"_s).as_random();
        auto old_seed = default_random->seed();
        auto new_seed = IntegerMethods::convert_to_native_type<nat_int_t>(env, seed);
        default_random->reseed(new_seed);
        return old_seed;
    }

    static Value urandom(Env *env, Value size) {
        auto integer = size.integer();
        if (integer.is_negative())
            env->raise("ArgumentError", "negative string size (or size too big)");
        if (integer.is_zero())
            return StringObject::create("", Encoding::ASCII_8BIT);

        size_t length = (size_t)integer.to_nat_int_t();
        auto buffer = new char[length];
#ifdef __linux__
        auto result = getrandom(buffer, length, 0);
        if (result == -1)
            env->raise_errno();
#else
        arc4random_buf(buffer, length);
#endif
        TM::String str { std::move(buffer), length };
        return StringObject::create(std::move(str), Encoding::ASCII_8BIT);
    }

private:
    RandomObject()
        : Object { Object::Type::Random, GlobalEnv::the()->Random() } { }

    RandomObject(ClassObject *klass)
        : Object { Object::Type::Random, klass } { }

    RandomObject(const RandomObject &other)
        : Object { other }
        , m_seed { other.m_seed }
        , m_generator { nat_rust_random_copy(other.m_generator) } { }

    void reseed(nat_int_t seed) {
        m_seed = seed;
        nat_rust_random_drop(m_generator);
        m_generator = nat_rust_random_create(seed);
    }

    nat_int_t m_seed;
    MersenneTwister *m_generator { nullptr };
};

}
