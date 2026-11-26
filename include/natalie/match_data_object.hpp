#pragma once

#include <cstddef>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/string_object.hpp"
#include "natalie/symbol_object.hpp"

namespace Natalie {

class MatchDataObject : public Object {
public:
    static MatchDataObject *create() {
        return new MatchDataObject {};
    }

    static MatchDataObject *create(ClassObject *klass) {
        return new MatchDataObject { klass };
    }

    static MatchDataObject *create(OnigRegion *region, const StringObject *string, RegexpObject *regexp) {
        return new MatchDataObject { region, string, regexp };
    }

    static MatchDataObject *create(const MatchDataObject &other) {
        return new MatchDataObject { other };
    }

    virtual ~MatchDataObject() override;

    StringObject *string() const;

    size_t size() const;
    size_t bytesize() const;
    bool is_empty() const;

    ssize_t beg_byte_index(size_t) const;
    ssize_t end_byte_index(size_t) const;

    Value array(int);
    Value group(int) const;
    ssize_t lookup_capture_name(Env *, Value, bool missing_ok) const;
    size_t named_capture_count() const;

    Value captures(Env *);
    bool has_captures() const { return size() > 1; }
    Value post_match(Env *);
    Value pre_match(Env *);
    Value regexp() const;
    Value to_s(Env *) const;

    virtual void visit_children(Visitor &visitor) const override final;

    virtual String dbg_inspect(int indent = 0) const override;

private:
    MatchDataObject();
    MatchDataObject(ClassObject *);
    MatchDataObject(OnigRegion *, const StringObject *, RegexpObject *);
    MatchDataObject(const MatchDataObject &);

    OnigRegion *region() const;
    RegexpObject *regexp_object() const;

    // Inline Rust MatchDataState.
    alignas(8) std::byte m_data[24];
};
}
