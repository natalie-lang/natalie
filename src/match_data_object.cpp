#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <new>

namespace Natalie {

namespace {
    struct named_captures_data {
        const MatchDataObject *match_data_object;
        Env *env;
        HashObject *named_captures;
        bool symbolize_names;
    };
};

extern "C" void nat_rust_init_match_data(void *, OnigRegion *, StringObject *, RegexpObject *) noexcept;
extern "C" bool nat_rust_clone_match_data(void *, const void *) noexcept;
extern "C" void nat_rust_drop_match_data(void *) noexcept;
extern "C" OnigRegion *nat_rust_match_data_region(const void *) noexcept;
extern "C" StringObject *nat_rust_match_data_subject(const void *) noexcept;
extern "C" RegexpObject *nat_rust_match_data_regexp(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_match_data(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

MatchDataObject::MatchDataObject()
    : MatchDataObject(GlobalEnv::the()->Object()->const_fetch("MatchData"_s).as_class()) { }

MatchDataObject::MatchDataObject(ClassObject *klass)
    : Object { Object::Type::MatchData, klass } {
    nat_rust_init_match_data(m_data, nullptr, nullptr, nullptr);
}

MatchDataObject::MatchDataObject(OnigRegion *region, const StringObject *subject, RegexpObject *regexp)
    : MatchDataObject() {
    auto *snapshot = const_cast<StringObject *>(subject);
    if (!snapshot->is_frozen()) {
        snapshot = StringObject::create(subject->klass());
        snapshot->set_str(subject->c_str(), subject->bytesize());
        snapshot->set_encoding(subject->encoding());
        snapshot->freeze();
    }
    nat_rust_init_match_data(m_data, region, snapshot, regexp);
}

MatchDataObject::MatchDataObject(const MatchDataObject &other)
    : Object { other } {
    if (!nat_rust_clone_match_data(m_data, other.m_data))
        throw std::bad_alloc {};
}

MatchDataObject::~MatchDataObject() {
    nat_rust_drop_match_data(m_data);
}

extern "C" OnigRegion *nat_rust_copy_match_region(const OnigRegion *source) noexcept {
    auto *copy = onig_region_new();
    if (!copy)
        return nullptr;
    onig_region_copy(copy, source);
    if (copy->num_regs != source->num_regs) {
        onig_region_free(copy, true);
        return nullptr;
    }
    return copy;
}

OnigRegion *MatchDataObject::region() const {
    return nat_rust_match_data_region(m_data);
}

StringObject *MatchDataObject::string() const {
    return nat_rust_match_data_subject(m_data);
}

RegexpObject *MatchDataObject::regexp_object() const {
    return nat_rust_match_data_regexp(m_data);
}

size_t MatchDataObject::size() const {
    auto *captures = region();
    return captures ? captures->num_regs : 0;
}

void MatchDataObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_match_data(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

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
    if (region()->num_regs == 0)
        return 0;

    return region()->end[0] - region()->beg[0];
}

// Keep this in sync with CaptureOffsets in match_data_object.rs.
enum class CaptureOffsets : uint8_t {
    Begin,
    End,
    Characters,
    Bytes,
};

extern "C" Rust::Status nat_rust_match_capture_offsets(Env *, const MatchDataObject *, uint64_t, CaptureOffsets, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_match_capture_bounds_error(Env *env, int64_t index, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("IndexError", "index {} out of matches", index);
    },
        native_exception, payload);
}

static Value capture_offsets(Env *env, const MatchDataObject *match, Value key, CaptureOffsets operation) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_capture_offsets(env, match, nat_llvm_pack(key), operation, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::byteoffset(Env *env, Value key) {
    return capture_offsets(env, this, key, CaptureOffsets::Bytes);
}

ssize_t MatchDataObject::beg_byte_index(size_t index) const {
    if (index >= size()) return -1;
    return region()->beg[index];
}

extern "C" ssize_t nat_rust_string_capture_char_index(const StringObject *, ssize_t) noexcept;

ssize_t MatchDataObject::beg_char_index(Env *, size_t index) const {
    return nat_rust_string_capture_char_index(string(), beg_byte_index(index));
}

ssize_t MatchDataObject::end_byte_index(size_t index) const {
    if (index >= size()) return -1;
    return region()->end[index];
}

bool MatchDataObject::is_empty() const {
    return region()->beg[0] == region()->end[0];
}

Value MatchDataObject::group(int index) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_capture(this, index, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::offset(Env *env, Value key) {
    return capture_offsets(env, this, key, CaptureOffsets::Characters);
}

Value MatchDataObject::begin(Env *env, Value key) const {
    return capture_offsets(env, this, key, CaptureOffsets::Begin);
}

Value MatchDataObject::captures(Env *env) {
    return this->array(1);
}

Value MatchDataObject::end(Env *env, Value key) const {
    return capture_offsets(env, this, key, CaptureOffsets::End);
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
    if (keys.as_array()->size() > static_cast<size_t>(onig_number_of_names(regexp_object()->m_regex)))
        return result;

    for (auto name : *keys.as_array()) {
        if (!name.is_symbol())
            env->raise("TypeError", "wrong argument type {} (expected Symbol)", name.klass()->inspect_module());
        const auto &str = name.as_symbol()->string();
        auto index = onig_name_to_backref_number(regexp_object()->m_regex, reinterpret_cast<const UChar *>(str.c_str()), reinterpret_cast<const UChar *>(str.c_str() + str.size()), region());
        if (index < 0)
            break;
        result->put(env, name, group(index));
    }
    return result;
}

bool MatchDataObject::eq(Env *env, Value other) const {
    if (!other.is_match_data()) return false;
    const auto other_md = other.as_match_data();
    return string()->eq(env, other_md->string()) && regexp_object()->eq(env, other_md->regexp_object());
}

Value MatchDataObject::inspect(Env *env) {
    StringObject *out = StringObject::create("#<MatchData");
    const auto names_size = static_cast<size_t>(onig_number_of_names(regexp_object()->m_regex));
    // NATFIXME: TM::StringView would work too, but we need a constructor from char *
    auto names = TM::Vector<TM::Optional<TM::String>> { names_size };
    onig_foreach_name(
        regexp_object()->m_regex,
        [](const UChar *name, const UChar *name_end, int group_size, int *group, regex_t *, void *data) -> int {
            auto names = static_cast<TM::Vector<TM::Optional<TM::String>> *>(data);
            for (int i = 0; i < group_size; i++) {
                const size_t len = name_end - name;
                names->insert(group[i] - 1, TM::String(reinterpret_cast<const char *>(name), len));
            }
            return 0;
        },
        &names);

    for (int i = 0; i < region()->num_regs; i++) {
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
        const auto backref_number = onig_name_to_backref_number(regexp_object()->m_regex, name, name + index.as_string()->bytesize(), region());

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
    if (!regexp_object())
        return HashObject::create();

    auto named_captures = HashObject::create();
    named_captures_data data { this, env, named_captures, symbolize_names_kwarg && symbolize_names_kwarg->is_truthy() };
    onig_foreach_name(
        regexp_object()->m_regex,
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
    if (!regexp_object())
        return ArrayObject::create();
    return regexp_object()->names();
}

Value MatchDataObject::post_match(Env *env) {
    if (region()->beg[0] == -1)
        return Value::nil();

    auto length = string()->bytesize() - region()->end[0];
    if (length == 0)
        return StringObject::create("", string()->encoding());

    return StringObject::create(string()->string().substring(region()->end[0], length), string()->encoding());
}

Value MatchDataObject::pre_match(Env *env) {
    if (region()->beg[0] == -1)
        return Value::nil();

    auto length = region()->beg[0];
    if (length == 0)
        return StringObject::create("", string()->encoding());

    return StringObject::create(string()->string().substring(0, length), string()->encoding());
}

Value MatchDataObject::regexp() const {
    if (!regexp_object()) return Value::nil();

    return regexp_object();
}

Value MatchDataObject::to_a(Env *env) {
    return this->array(0);
}

Value MatchDataObject::to_s(Env *env) const {
    assert(size() > 0);
    return group(0);
}

extern "C" Rust::Status nat_rust_match_values_at(Env *, const MatchDataObject *, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_match_values_size_error(Env *env, size_t size, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("IndexError", "index {} too big", size);
    },
        native_exception, payload);
}

ArrayObject *MatchDataObject::values_at(Env *env, Args &&args) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_values_at(env, this, &args, args.size(), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array();
}

ssize_t MatchDataObject::lookup_capture_name(Env *env, Value name) const {
    if (!name.is_string() && !name.is_symbol())
        return -1;

    const auto &bytes = name.is_string() ? name.as_string()->string() : name.as_symbol()->string();
    const auto *begin = reinterpret_cast<const UChar *>(bytes.c_str());
    auto index = onig_name_to_backref_number(regexp_object()->m_regex, begin, begin + bytes.size(), region());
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
        string() ? string()->dbg_inspect() : "null",
        regexp_object() ? regexp_object()->dbg_inspect() : "null",
        region() ? region()->num_regs : -1);
    if (region()) {
        for (int i = 0; i < region()->num_regs; i++) {
            if (i > 0)
                str.append(", ");
            str.append(String::format("{}..{}", region()->beg[i], region()->end[i]));
        }
    }
    str.append("]>");
    return str;
}

}
