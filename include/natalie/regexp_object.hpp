#pragma once

#include <cstddef>

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"
#include "natalie/global_env.hpp"
#include "natalie/macros.hpp"
#include "natalie/object.hpp"
#include "natalie/string_object.hpp"
#include "natalie/symbol_object.hpp"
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

// Regexps are laid out by src/regexp_object.rs. These wrap its entry points
// and the Onigmo glue that needs C++ types.

Value regexp_new(Env *, const StringObject *pattern, int options = 0, EncodingObject *encoding = nullptr);
Value regexp_new(Env *, const String &pattern, int options = 0, EncodingObject *encoding = nullptr);
Value regexp_compile(Env *, ClassObject *klass, Value pattern, Optional<Value> flags = {});
Value regexp_quote(Env *, Value);
EncodingObject *onig_encoding_to_ruby_encoding(OnigEncoding encoding);
OnigEncoding ruby_encoding_to_onig_encoding(NonNullPtr<const EncodingObject> encoding);
regex_t *regexp_compiled(Value regexp);
const StringObject *regexp_pattern(Value regexp);
EncodingObject *regexp_encoding(Value regexp);
void regexp_assert_initialized(Env *, Value regexp);
Value regexp_names(Env *, Value regexp);
Value regexp_hash(Env *, Value regexp);
bool regexp_equal(Value left, Value right);

}
