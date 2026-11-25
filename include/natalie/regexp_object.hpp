#pragma once

#include <cstddef>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/string_object.hpp"
#include "tm/string.hpp"

extern "C" {
#include "onigmo.h"
}

#define ENUMERATE_REGEX_OPTS(C)         \
    C(IgnoreCase, IGNORECASE, 1)        \
    C(Extended, EXTENDED, 2)            \
    C(MultiLine, MULTILINE, 4)          \
    C(FixedEncoding, FIXEDENCODING, 16) \
    C(NoEncoding, NOENCODING, 32)

namespace Natalie {

using namespace TM;

enum RegexOpts {
#define REGEX_OPTS_ENUM_VALUES(cpp_name, ruby_name, bits) cpp_name = bits,
    ENUMERATE_REGEX_OPTS(REGEX_OPTS_ENUM_VALUES)
#undef REGEX_OPTS_ENUM_VALUES
};

class RegexpObject : public Object {
public:
    static RegexpObject *create() {
        return new RegexpObject();
    }

    static RegexpObject *create(ClassObject *klass) {
        return new RegexpObject(klass);
    }

    static RegexpObject *create(Env *env, const RegexpObject &other) {
        return new RegexpObject(env, other);
    }

    static RegexpObject *create(Env *env, const StringObject *pattern, int options = 0, EncodingObject *encoding = nullptr) {
        return new RegexpObject(env, pattern, options, encoding);
    }

    static RegexpObject *create(Env *env, const String pattern, int options = 0, EncodingObject *encoding = nullptr) {
        return new RegexpObject(env, pattern, options, encoding);
    }

    virtual ~RegexpObject();

    static Value compile(Env *env, ClassObject *klass, Value pattern, Optional<Value> flags = {}) {
        if (!klass)
            klass = GlobalEnv::the()->Regexp();
        RegexpObject *regexp;
        if (klass)
            regexp = new RegexpObject { klass };
        else
            regexp = new RegexpObject;
        if (flags)
            regexp->send(env, "initialize"_s, { pattern, flags.value() });
        else
            regexp->send(env, "initialize"_s, { pattern });
        return regexp;
    }

    static EncodingObject *onig_encoding_to_ruby_encoding(OnigEncoding encoding);
    static OnigEncoding ruby_encoding_to_onig_encoding(NonNullPtr<const EncodingObject> encoding);
    static Value last_match(Env *, Optional<Value>);
    static Value quote(Env *, Value);
    static Value try_convert(Env *, Value);
    static Value regexp_union(Env *, Args &&);

    static Value literal(Env *env, const char *pattern, int options = 0, EncodingObject *encoding = nullptr) {
        auto regex = new RegexpObject(env, pattern, options, encoding);
        regex->freeze();
        return regex;
    }

    Value hash(Env *env) {
        assert_initialized(env);
        auto hash = (options() & ~RegexOpts::NoEncoding & ~RegexOpts::FixedEncoding) + HashKeyHandler<String>::hash(pattern()->string());
        return Value::integer(hash);
    }

    void initialize_internal(Env *, const StringObject *, int = 0, EncodingObject * = nullptr);

    bool is_initialized() const { return compiled() != nullptr; }

    void assert_initialized(Env *env) const {
        if (!is_initialized())
            env->raise("TypeError", "uninitialized Regexp");
    }

    const StringObject *pattern() const;
    EncodingObject *encoding() const;
    int options() const;

    int options(Env *env) const {
        assert_initialized(env);
        return options();
    }

    bool operator==(const RegexpObject &other) const;

    bool casefold(Env *env) const {
        assert_initialized(env);
        return options() & RegexOpts::IgnoreCase;
    }

    long search(Env *env, const StringObject *string_obj, long start, OnigRegion *region, OnigOptionType options, bool reverse = false);

    bool eq(Env *env, Value other) const {
        assert_initialized(env);
        if (!other.is_regexp()) return false;
        RegexpObject *other_regexp = other.as_regexp();
        other_regexp->assert_initialized(env);
        return *this == *other_regexp;
    }

    bool eqeqeq(Env *env, Value other) {
        assert_initialized(env);
        if (!other.is_string() && !other.is_symbol()) {
            if (!other.respond_to(env, "to_str"_s))
                return false;
            other = other.to_str(env);
        }
        return match(env, other).is_truthy();
    }

    Value tilde(Env *env) {
        return send(env, "=~"_s, { env->global_get("$_"_s) });
    }

    bool is_fixed_encoding() const {
        return options() & RegexOpts::FixedEncoding;
    }

    bool has_match(Env *env, Value, Optional<Value>);
    Value initialize(Env *, Value, Optional<Value>);
    Value inspect(Env *env);
    Value eqtilde(Env *env, Value);
    Value match(Env *env, Value, Optional<Value> = {}, Block * = nullptr);
    Value match_at_byte_offset(Env *env, StringObject *, size_t, bool reverse = false);
    Value named_captures(Env *) const;
    Value names(Env *) const;
    Value source(Env *env) const;
    Value to_s(Env *env) const;

    virtual String dbg_inspect(int indent = 0) const override;

    virtual void visit_children(Visitor &visitor) const override;

private:
    RegexpObject();
    RegexpObject(ClassObject *klass);
    RegexpObject(Env *, const RegexpObject &);
    RegexpObject(Env *, const StringObject *, int = 0, EncodingObject * = nullptr);
    RegexpObject(Env *, const String, int = 0, EncodingObject * = nullptr);

    friend MatchDataObject;

    regex_t *compiled() const;

    // Inline Rust RegexpState.
    alignas(8) std::byte m_data[24];
};

}
