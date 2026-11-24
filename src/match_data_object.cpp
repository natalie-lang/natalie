#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

namespace {
    struct named_captures_data {
        const MatchDataObject *match_data_object;
        Env *env;
        HashObject *named_captures;
        bool symbolize_names;
    };
};

extern "C" Rust::Status nat_rust_match_capture_array(const MatchDataObject *, size_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_match_capture(const MatchDataObject *, int64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_match_capture_ref(Env *, MatchDataObject *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" size_t nat_rust_match_capture_count(const MatchDataObject *match) noexcept {
    return match->size();
}

extern "C" const StringObject *nat_rust_match_subject(const MatchDataObject *match) noexcept {
    return match->string();
}

extern "C" ssize_t nat_rust_match_capture_span(const MatchDataObject *match, size_t index, ssize_t *end) noexcept {
    *end = match->end_byte_index(index);
    return match->beg_byte_index(index);
}

Value MatchDataObject::array(int start) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_capture_array(this, start, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

size_t MatchDataObject::bytesize() const {
    if (m_region->num_regs == 0)
        return 0;

    return m_region->end[0] - m_region->beg[0];
}

Value MatchDataObject::byteoffset(Env *env, Value n) {
    nat_int_t index;
    if (n.is_string() || n.is_symbol()) {
        const auto &str = n.type() == Object::Type::String ? n.as_string()->string() : n.as_symbol()->string();
        index = onig_name_to_backref_number(m_regexp->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), m_region);
        if (index < 0)
            env->raise("IndexError", "undefined group name reference: {}", str);
    } else {
        index = n.to_int(env).to_nat_int_t();
        if (index < 0 || index >= static_cast<nat_int_t>(size()))
            env->raise("IndexError", "index {} out of matches", index);
    }

    auto begin = m_region->beg[index];
    auto end = m_region->end[index];
    if (begin == -1)
        return ArrayObject::create({ Value::nil(), Value::nil() });

    return ArrayObject::create({ Value::integer(begin), Value::integer(end) });
}

ssize_t MatchDataObject::beg_byte_index(size_t index) const {
    if (index >= size()) return -1;
    return m_region->beg[index];
}

extern "C" ssize_t nat_rust_string_capture_char_index(const StringObject *, ssize_t) noexcept;
extern "C" void nat_rust_string_capture_char_offsets(const StringObject *, ssize_t *, ssize_t *) noexcept;

ssize_t MatchDataObject::beg_char_index(Env *, size_t index) const {
    return nat_rust_string_capture_char_index(m_string, beg_byte_index(index));
}

ssize_t MatchDataObject::end_byte_index(size_t index) const {
    if (index >= size()) return -1;
    return m_region->end[index];
}

ssize_t MatchDataObject::end_char_index(Env *, size_t index) const {
    return nat_rust_string_capture_char_index(m_string, end_byte_index(index));
}

bool MatchDataObject::is_empty() const {
    return m_region->beg[0] == m_region->end[0];
}

Value MatchDataObject::group(int index) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_capture(this, index, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::offset(Env *env, Value n) {
    nat_int_t index;
    if (n.is_string() || n.is_symbol()) {
        const auto &str = n.type() == Object::Type::String ? n.as_string()->string() : n.as_symbol()->string();
        index = onig_name_to_backref_number(m_regexp->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), m_region);
        if (index < 0 || index >= m_region->num_regs)
            env->raise("IndexError", "undefined group name reference: {}", n.to_s(env)->c_str());
    } else {
        index = IntegerMethods::convert_to_nat_int_t(env, n);
        if (index < 0 || index >= m_region->num_regs)
            env->raise("IndexError", "index {} out of matches", index);
    }

    ssize_t begin = m_region->beg[index];
    ssize_t end = m_region->end[index];
    if (begin == -1)
        return ArrayObject::create({ Value::nil(), Value::nil() });

    nat_rust_string_capture_char_offsets(m_string, &begin, &end);
    return ArrayObject::create({ Value::integer(begin), Value::integer(end) });
}

Value MatchDataObject::begin(Env *env, Value start) const {
    nat_int_t index;
    if (start.is_string() || start.is_symbol()) {
        const auto &str = start.type() == Object::Type::String ? start.as_string()->string() : start.as_symbol()->string();
        index = onig_name_to_backref_number(m_regexp->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), m_region);
        if (index < 0 || index >= m_region->num_regs)
            env->raise("IndexError", "undefined group name reference: {}", start.to_s(env)->c_str());
    } else {
        index = start.to_int(env).to_nat_int_t();
        if (index < 0 || index >= m_region->num_regs)
            env->raise("IndexError", "index {} out of matches", index);
    }
    if (group(index).is_nil())
        return Value::nil();
    return IntegerMethods::from_ssize_t(env, beg_char_index(env, (size_t)index));
}

Value MatchDataObject::captures(Env *env) {
    return this->array(1);
}

Value MatchDataObject::end(Env *env, Value end) const {
    nat_int_t index;
    if (end.is_string() || end.is_symbol()) {
        const auto &str = end.type() == Object::Type::String ? end.as_string()->string() : end.as_symbol()->string();
        index = onig_name_to_backref_number(m_regexp->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), m_region);
    } else {
        index = end.to_int(env).to_nat_int_t();
    }
    if (index < 0)
        env->raise("IndexError", "bad index");
    if (group(index).is_nil())
        return Value::nil();
    return IntegerMethods::from_ssize_t(env, end_char_index(env, (size_t)index));
}

Value MatchDataObject::deconstruct_keys(Env *env, Value keys) {
    if (keys.is_nil()) {
        auto result = HashObject::create();
        for (auto name : *names().as_array()) {
            auto value = ref(env, name);
            result->put(env, name.as_string()->to_sym(env), value);
        }
        return result;
    }

    if (!keys.is_array())
        env->raise("TypeError", "wrong argument type {} (expected Array)", keys.klass()->inspect_module());

    auto result = HashObject::create();
    if (keys.as_array()->size() > static_cast<size_t>(onig_number_of_names(m_regexp->m_regex)))
        return result;

    for (auto name : *keys.as_array()) {
        if (!name.is_symbol())
            env->raise("TypeError", "wrong argument type {} (expected Symbol)", name.klass()->inspect_module());
        const auto &str = name.as_symbol()->string();
        auto index = onig_name_to_backref_number(m_regexp->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), m_region);
        if (index < 0)
            break;
        result->put(env, name, group(index));
    }
    return result;
}

bool MatchDataObject::eq(Env *env, Value other) const {
    if (!other.is_match_data()) return false;
    const auto other_md = other.as_match_data();
    return m_string->eq(env, other_md->m_string) && m_regexp->eq(env, other_md->m_regexp);
}

Value MatchDataObject::inspect(Env *env) {
    StringObject *out = StringObject::create("#<MatchData");
    const auto names_size = static_cast<size_t>(onig_number_of_names(m_regexp->m_regex));
    // NATFIXME: TM::StringView would work too, but we need a constructor from char *
    auto names = TM::Vector<TM::Optional<TM::String>> { names_size };
    onig_foreach_name(
        m_regexp->m_regex,
        [](const UChar *name, const UChar *name_end, int group_size, int *group, regex_t *, void *data) -> int {
            auto names = static_cast<TM::Vector<TM::Optional<TM::String>> *>(data);
            for (int i = 0; i < group_size; i++) {
                const size_t len = name_end - name;
                names->insert(group[i] - 1, TM::String(reinterpret_cast<const char *>(name), len));
            }
            return 0;
        },
        &names);

    for (int i = 0; i < m_region->num_regs; i++) {
        out->append_char(' ');
        if (i > 0) {
            if (static_cast<size_t>(i) <= names_size && names[i - 1]) {
                out->append(names[i - 1].value());
            } else {
                out->append(i);
            }
            out->append_char(':');
        }
        out->append(this->group(i).inspected(env));
    }
    out->append_char('>');
    return out;
}

Value MatchDataObject::match(Env *env, Value index) {
    if (!index.is_integer()) {
        if (index.is_symbol())
            index = index.to_s(env);

        auto name = reinterpret_cast<const UChar *>(index.to_str(env)->c_str());
        const auto backref_number = onig_name_to_backref_number(m_regexp->m_regex, name, name + index.as_string()->bytesize(), m_region);

        return group(backref_number);
    }
    auto match = this->group(IntegerMethods::convert_to_int(env, index));
    if (match.is_nil()) {
        return Value::nil();
    }
    return match;
}

Value MatchDataObject::match_length(Env *env, Value index) {
    auto match = this->match(env, index);
    if (match.is_nil()) {
        return match;
    }
    return match.as_string()->size(env);
}

Value MatchDataObject::named_captures(Env *env, Optional<Value> symbolize_names_kwarg) const {
    if (!m_regexp)
        return HashObject::create();

    auto named_captures = HashObject::create();
    named_captures_data data { this, env, named_captures, symbolize_names_kwarg && symbolize_names_kwarg->is_truthy() };
    onig_foreach_name(
        m_regexp->m_regex,
        [](const UChar *name, const UChar *name_end, int groups_size, int *groups, regex_t *regex, void *data) -> int {
            auto match_data_object = (static_cast<named_captures_data *>(data))->match_data_object;
            auto env = (static_cast<named_captures_data *>(data))->env;
            auto named_captures = (static_cast<named_captures_data *>(data))->named_captures;
            const size_t length = name_end - name;
            Value key;
            if ((static_cast<named_captures_data *>(data))->symbolize_names) {
                key = SymbolObject::intern(reinterpret_cast<const char *>(name), length, RegexpObject::onig_encoding_to_ruby_encoding(regex->enc));
            } else {
                key = StringObject::create(reinterpret_cast<const char *>(name), length, RegexpObject::onig_encoding_to_ruby_encoding(regex->enc));
            }
            Value value = Value::nil();
            for (int i = groups_size - 1; i >= 0; i--) {
                auto v = match_data_object->group(groups[i]);
                if (!v.is_nil()) {
                    value = v;
                    break;
                }
            }
            named_captures->put(env, key, value);
            return 0;
        },
        &data);
    return named_captures;
}

Value MatchDataObject::names() const {
    if (!m_regexp)
        return ArrayObject::create();
    return m_regexp->names();
}

Value MatchDataObject::post_match(Env *env) {
    if (m_region->beg[0] == -1)
        return Value::nil();

    auto length = m_string->bytesize() - m_region->end[0];
    if (length == 0)
        return StringObject::create("", m_string->encoding());

    return StringObject::create(m_string->string().substring(m_region->end[0], length), m_string->encoding());
}

Value MatchDataObject::pre_match(Env *env) {
    if (m_region->beg[0] == -1)
        return Value::nil();

    auto length = m_region->beg[0];
    if (length == 0)
        return StringObject::create("", m_string->encoding());

    return StringObject::create(m_string->string().substring(0, length), m_string->encoding());
}

Value MatchDataObject::regexp() const {
    if (!m_regexp) return Value::nil();

    return m_regexp;
}

Value MatchDataObject::to_a(Env *env) {
    return this->array(0);
}

Value MatchDataObject::to_s(Env *env) const {
    assert(size() > 0);
    return group(0);
}

ArrayObject *MatchDataObject::values_at(Env *env, Args &&args) {
    auto result = ArrayObject::create();
    for (size_t i = 0; i < args.size(); i++) {
        auto key = args[i];
        if (key.is_range()) {
            auto range = key.as_range();
            if (range->begin().is_integer() && range->begin().integer() < -static_cast<nat_int_t>(size()))
                env->raise("RangeError", "{} out of range", range->inspected(env));
            auto append = ref(env, range);
            if (!append.is_nil())
                result->concat(env, { append });
            if (range->begin().is_integer()) {
                auto size = range->send(env, "size"_s);
                auto copied = append.is_array() ? append.as_array()->size() : 0;
                if (size.is_integer() && size.integer() > static_cast<nat_int_t>(copied)) {
                    for (nat_int_t i = copied; i < size.integer().to_nat_int_t(); i++)
                        result->push(Value::nil());
                }
            }
        } else {
            result->push(ref(env, key));
        }
    }
    return result;
}

ssize_t MatchDataObject::lookup_capture_name(Env *env, Value name) const {
    if (!name.is_string() && !name.is_symbol())
        return -1;

    const auto &bytes = name.is_string() ? name.as_string()->string() : name.as_symbol()->string();
    const auto *begin = reinterpret_cast<const UChar *>(bytes.c_str());
    auto index = onig_name_to_backref_number(m_regexp->m_regex, begin, begin + bytes.size(), m_region);
    if (index < 0)
        env->raise("IndexError", "undefined group name reference: {}", bytes);
    return index;
}

extern "C" Rust::Status nat_rust_lookup_capture_name(Env *env, const MatchDataObject *match, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<uint64_t>(match->lookup_capture_name(env, nat_llvm_unpack(name)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_capture_index_error(Env *env, int64_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("RangeError", "integer {} too {} to convert to 'int'", index, index < 0 ? "small" : "big");
    },
        native_exception, payload);
}

Value MatchDataObject::ref(Env *env, Value index, Optional<Value> count) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_capture_ref(env, this, nat_llvm_pack(index), nat_llvm_pack(count.value_or(Value::nil())), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

String MatchDataObject::dbg_inspect(int indent) const {
    auto str = String::format("<MatchDataObject string={} regexp={} indices=[",
        m_string ? m_string->dbg_inspect() : "null",
        m_regexp ? m_regexp->dbg_inspect() : "null",
        m_region ? m_region->num_regs : -1);
    if (m_region) {
        for (int i = 0; i < m_region->num_regs; i++) {
            if (i > 0)
                str.append(", ");
            str.append(String::format("{}..{}", m_region->beg[i], m_region->end[i]));
        }
    }
    str.append("]>");
    return str;
}

}
