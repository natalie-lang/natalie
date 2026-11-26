#pragma once

#include <string.h>
#include <time.h>

#include "natalie/forward.hpp"
#include "natalie/integer.hpp"
#include "natalie/object.hpp"
#include "tm/optional.hpp"

namespace Natalie {

// Keep in sync with TimeState in src/time_object.rs. A zero subsec word
// means no fractional seconds.
struct TimeState {
    uint64_t integer { 0 };
    uint64_t subsec { 0 };
    struct tm time {};
    char *zone { nullptr };
    int32_t mode { 0 };
};

class TimeObject : public Object {
public:
    static TimeObject *create(ClassObject *klass) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new TimeObject { klass };
    }

    static TimeObject *create(const TimeObject &other) {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        return new TimeObject { other };
    }

    ~TimeObject() {
        free(m_state.zone);
    }

    TimeState *state() { return &m_state; }

    Value to_i(Env *) const { return unpack(m_state.integer); }
    Value to_s(Env *);

    static Value build_string(const tm *, const char *, Encoding = Encoding::US_ASCII);

    virtual void visit_children(Visitor &visitor) const override {
        Object::visit_children(visitor);
        visitor.visit(unpack(m_state.integer));
        if (m_state.subsec)
            visitor.visit(unpack(m_state.subsec));
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<TimeObject {h}>", this);
    }

private:
    static Value unpack(uint64_t bits) {
        Value value;
        memcpy(static_cast<void *>(&value), &bits, sizeof(value));
        return value;
    }

    TimeObject()
        : Object { Object::Type::Time, GlobalEnv::the()->Time() } { }

    TimeObject(ClassObject *klass)
        : Object { Object::Type::Time, klass } { }

    TimeObject(const TimeObject &other)
        : Object { other }
        , m_state { other.m_state } {
        if (other.m_state.zone) {
            m_state.zone = strdup(other.m_state.zone);
            m_state.time.tm_zone = m_state.zone;
        }
    }

    TimeState m_state {};
};

}
