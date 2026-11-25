#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

#include <new>

namespace Natalie {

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

extern "C" Rust::Status nat_rust_match_named_hash(Env *, const MatchDataObject *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value match_named_hash(Env *env, const MatchDataObject *match, Value keys, bool symbolize) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_named_hash(env, match, nat_llvm_pack(keys), symbolize, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::deconstruct_keys(Env *env, Value keys) {
    return match_named_hash(env, this, keys, true);
}

extern "C" bool nat_rust_match_equal(const MatchDataObject *, const MatchDataObject *) noexcept;
extern "C" Rust::Status nat_rust_match_hash(Env *, const MatchDataObject *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_match_inputs_equal(const MatchDataObject *left, const MatchDataObject *right) noexcept {
    auto *left_subject = left->string();
    auto *right_subject = right->string();
    auto left_regexp = left->regexp();
    auto right_regexp = right->regexp();
    return left_subject && right_subject && left_subject->eql(right_subject)
        && !left_regexp.is_nil() && !right_regexp.is_nil()
        && *left_regexp.as_regexp() == *right_regexp.as_regexp();
}

extern "C" Rust::Status nat_rust_match_hash_inputs(Env *env, const MatchDataObject *match, int64_t *regexp_digest, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto regexp = match->regexp();
        *regexp_digest = regexp.is_nil() ? 0 : regexp.as_regexp()->hash(env).integer().to_nat_int_t();
        auto *subject = match->string();
        return subject ? HashKeyHandler<TM::String>::hash(subject->string()) : 0;
    },
        native_exception, payload);
}

bool MatchDataObject::eq(Env *, Value other) const {
    return other.is_match_data() && nat_rust_match_equal(this, other.as_match_data());
}

Value MatchDataObject::hash(Env *env) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_hash(env, this, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::capture_labels() const {
    if (named_capture_count() == 0)
        return Value::nil();

    auto *labels = ArrayObject::create(size());
    struct Enumeration {
        ArrayObject *labels;
        std::exception_ptr exception;
        uint64_t payload { 0 };
        Rust::Status status { Rust::Status::Ok };
    } enumeration { labels };
    onig_foreach_name(
        regexp_object()->compiled(),
        [](const UChar *name, const UChar *end, int count, int *groups, regex_t *regex, void *context) -> int {
            auto &enumeration = *static_cast<Enumeration *>(context);
            enumeration.status = Rust::capture_status([&] {
                auto *label = StringObject::create(reinterpret_cast<const char *>(name), end - name, RegexpObject::onig_encoding_to_ruby_encoding(regex->enc));
                for (int i = 0; i < count; ++i)
                    enumeration.labels->set(groups[i], label);
                return Rust::Status::Ok;
            },
                &enumeration.exception, &enumeration.payload);
            return enumeration.status == Rust::Status::Ok ? 0 : 1;
        },
        &enumeration);
    Rust::unwrap(enumeration.status, enumeration.payload, enumeration.exception);
    return labels;
}

extern "C" Rust::Status nat_rust_match_capture_labels(const MatchDataObject *match, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(match->capture_labels());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_append_capture_number(uint64_t output, size_t number, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(output).as_string()->append(number);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_append_inspected(Env *env, uint64_t output, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(output).as_string()->append(nat_llvm_unpack(value).inspected(env));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_inspect(Env *, const MatchDataObject *, std::exception_ptr *, uint64_t *) noexcept;

Value MatchDataObject::inspect(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_inspect(env, this, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_match_extract(Env *, const MatchDataObject *, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value extract_match(Env *env, const MatchDataObject *match, Value key, bool length_only) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_extract(env, match, nat_llvm_pack(key), length_only, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::match(Env *env, Value key) {
    return extract_match(env, this, key, false);
}

Value MatchDataObject::match_length(Env *env, Value key) {
    return extract_match(env, this, key, true);
}

Value MatchDataObject::named_captures(Env *env, Optional<Value> symbolize_names) const {
    return match_named_hash(env, this, Value::nil(), symbolize_names && symbolize_names->is_truthy());
}

size_t MatchDataObject::named_capture_count() const {
    return regexp_object() ? onig_number_of_names(regexp_object()->compiled()) : 0;
}

extern "C" size_t nat_rust_match_named_count(const MatchDataObject *match) noexcept {
    return match->named_capture_count();
}

extern "C" Rust::Status nat_rust_match_list_names(const MatchDataObject *match, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(match->names());
    },
        native_exception, payload);
}

extern "C" bool nat_rust_match_key_at(uint64_t keys, size_t index, uint64_t *value) noexcept {
    const auto *array = nat_llvm_unpack(keys).as_array();
    if (index >= array->size())
        return false;
    *value = nat_llvm_pack((*array)[index]);
    return true;
}

extern "C" bool nat_rust_match_key_is_symbol(uint64_t key) noexcept {
    return nat_llvm_unpack(key).is_symbol();
}

extern "C" Rust::Status nat_rust_match_named_type_error(Env *env, uint64_t value, bool symbol, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "wrong argument type {} (expected {})", nat_llvm_unpack(value).klass()->inspect_module(), symbol ? "Symbol" : "Array");
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_symbolize_key(Env *env, uint64_t name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(name).as_string()->to_sym(env));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_create_hash(std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(HashObject::create());
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_hash_put(Env *env, uint64_t hash, uint64_t key, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        nat_llvm_unpack(hash).as_hash()->put(env, nat_llvm_unpack(key), nat_llvm_unpack(value));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

Value MatchDataObject::names() const {
    if (!regexp_object())
        return ArrayObject::create();
    return regexp_object()->names();
}

extern "C" Rust::Status nat_rust_match_surrounding(const MatchDataObject *, bool, std::exception_ptr *, uint64_t *) noexcept;

static Value surrounding_match(const MatchDataObject *match, bool after) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_match_surrounding(match, after, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

Value MatchDataObject::post_match(Env *) {
    return surrounding_match(this, true);
}

Value MatchDataObject::pre_match(Env *) {
    return surrounding_match(this, false);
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

ssize_t MatchDataObject::lookup_capture_name(Env *env, Value name, bool missing_ok) const {
    if (!name.is_string() && !name.is_symbol())
        return -1;

    const auto &bytes = name.is_string() ? name.as_string()->string() : name.as_symbol()->string();
    const auto *begin = reinterpret_cast<const UChar *>(bytes.c_str());
    auto index = onig_name_to_backref_number(regexp_object()->compiled(), begin, begin + bytes.size(), region());
    if (index < 0) {
        if (!missing_ok)
            env->raise("IndexError", "undefined group name reference: {}", bytes);
        return -1;
    }
    return index;
}

extern "C" Rust::Status nat_rust_lookup_capture_name(Env *env, const MatchDataObject *match, uint64_t name, bool missing_ok, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return static_cast<uint64_t>(match->lookup_capture_name(env, nat_llvm_unpack(name), missing_ok));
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
