#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <initializer_list>
#include <vector>

namespace Natalie {

extern "C" size_t nat_rust_argument_window(const Args *args, size_t *start, bool *has_keywords) noexcept {
    *start = args->start_index();
    *has_keywords = args->has_keyword_hash();
    return args->size();
}

extern "C" size_t nat_rust_argument_offset(const Rust::ArgsCursor *, size_t stack_len, size_t index) noexcept;

Value Args::operator[](size_t index) const {
    return (*tl_current_arg_stack)[m_cursor.start + index];
}

extern "C" uint64_t nat_rust_argument_value(const Args *args, size_t index) noexcept {
    return nat_llvm_pack((*args)[index]);
}

Value Args::at(size_t index) const {
    return tl_current_arg_stack->at(m_cursor.start + index);
}

Value Args::at(size_t index, Value default_value) const {
    auto result = maybe_at(index);
    if (result)
        return result.value();
    return default_value;
}

Optional<Value> Args::maybe_at(size_t index) const {
    auto offset = nat_rust_argument_offset(&m_cursor, tl_current_arg_stack->size(), index);
    if (offset == SIZE_MAX)
        return Optional<Value>();
    return (*tl_current_arg_stack)[offset];
}

static Rust::ArgsCursor make_cursor(size_t start, size_t size, bool has_keyword_hash) {
    auto keyword_index = has_keyword_hash ? static_cast<ssize_t>(start) + static_cast<ssize_t>(size) - 1 : -1;
    return { start, size, keyword_index };
}

extern "C" void nat_rust_append_arguments(ArrayStorage *, const Rust::ArgsSource *, size_t) noexcept;

extern "C" Rust::Status nat_rust_push_args(size_t count, const Rust::ArgsSource *source, size_t *start, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    *start = tl_current_arg_stack->size();
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        nat_rust_append_arguments(tl_current_arg_stack, source, count);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" void nat_rust_pop_args(size_t start) noexcept {
    tl_current_arg_stack->set_size(start);
}

Args::Args()
    : m_cursor { make_cursor(tl_current_arg_stack->size(), 0, false) } { }

Args::~Args() {
    if (m_owns_stack_frame)
        nat_rust_pop_args(m_args_original_start_index);
}

Args::Args(size_t size, const Value *data, bool has_keyword_hash)
    : m_cursor { make_cursor(tl_current_arg_stack->size(), size, has_keyword_hash) } {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    const Rust::ArgsSource source { Rust::ArgsSource::Kind::Tagged, data };
    nat_rust_append_arguments(tl_current_arg_stack, &source, size);
}

Args::Args(const TM::Vector<Value> &vec, bool has_keyword_hash)
    : Args { vec.size(), vec.data(), has_keyword_hash } { }

Args::Args(ArrayObject *array, bool has_keyword_hash)
    : Args {} {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    const Rust::ArgsSource source { Rust::ArgsSource::Kind::Array, array };
    const auto size = array->size();
    nat_rust_append_arguments(tl_current_arg_stack, &source, size);
    m_cursor = make_cursor(m_cursor.start, size, has_keyword_hash);
    m_args_original_size = size;
}

Args::Args(std::initializer_list<Value> args, bool has_keyword_hash)
    : Args { args.size(), args.begin(), has_keyword_hash } { }

Args::Args(Args &other)
    : Args { other.size(), other.data(), other.has_keyword_hash() } { }

Args::Args(BorrowedStackFrame, size_t start, size_t size, bool has_keyword_hash)
    : m_cursor { make_cursor(start, size, has_keyword_hash) }
    , m_owns_stack_frame { false } {
    assert(start + size == tl_current_arg_stack->size());
}

Args Args::borrow_stack_frame(size_t start, size_t size, bool has_keyword_hash) {
    return Args(BorrowedStackFrame {}, start, size, has_keyword_hash);
}

// Keep these tags in sync with ArgTake in src/args.rs.
enum class ArgTake : uint32_t {
    Empty = 0,
    Positional,
    Keyword,
};

extern "C" ArgTake nat_rust_take_arg(Rust::ArgsCursor *, bool from_front, bool include_keywords, size_t *index) noexcept;
extern "C" void nat_rust_remove_keyword_arg(Rust::ArgsCursor *) noexcept;

Value Args::take(bool from_front, bool include_keyword_hash) {
    size_t index;
    auto kind = nat_rust_take_arg(&m_cursor, from_front, include_keyword_hash, &index);
    if (kind == ArgTake::Keyword)
        return pop_keyword_hash();
    assert(kind == ArgTake::Positional);
    return (*tl_current_arg_stack)[index];
}

Value Args::shift(Env *, bool include_keyword_hash) {
    return take(true, include_keyword_hash);
}

Value Args::pop(Env *, bool include_keyword_hash) {
    return take(false, include_keyword_hash);
}

Value Args::first() const {
    assert(m_cursor.len > 0);
    return (*tl_current_arg_stack)[m_cursor.start];
}

Value Args::last() const {
    assert(m_cursor.len > 0);
    return (*tl_current_arg_stack)[m_cursor.start + m_cursor.len - 1];
}

ArrayObject *Args::to_array(bool include_keyword_hash) const {
    return ArrayObject::create(size(include_keyword_hash), tl_current_arg_stack->data() + m_cursor.start);
}

extern "C" Rust::Status nat_rust_project_block_args(Env *, size_t start, size_t count, ssize_t min, ssize_t max, bool spread, bool as_method, std::exception_ptr *, uint64_t *) noexcept;

extern "C" uint64_t nat_rust_block_argument_at(size_t index) noexcept {
    return nat_llvm_pack(tl_current_arg_stack->at(index));
}

extern "C" Rust::Status nat_rust_materialize_block_args(size_t start, size_t count, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(ArrayObject::create(count, tl_current_arg_stack->data() + start)); },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_resize_block_args(Env *env, uint64_t receiver, size_t target, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto array = nat_llvm_unpack(receiver).as_array();
        auto size = array->size();
        if (target < size)
            array->truncate(target);
        else
            array->fill(env, Value::nil(), Value::integer(size), Value::integer(target - size), nullptr);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

ArrayObject *Args::to_array_for_block(Env *env, ssize_t min_count, ssize_t max_count, bool spread, bool include_keyword_hash) const {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_project_block_args(env, m_cursor.start, size(include_keyword_hash), min_count, max_count, spread, env->method() != nullptr, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array();
}

static Vector<String> keyword_names(std::initializer_list<const String> keywords) {
    Vector<String> names;
    for (const auto &name : keywords)
        names.push(name);
    return names;
}

void Args::ensure_argc_is(Env *env, size_t expected, bool has_keywords, std::initializer_list<const String> keywords) const {
    ensure_argc_is(env, expected, has_keywords, keyword_names(keywords));
}

void Args::ensure_argc_is(Env *env, size_t expected, bool has_keywords, const Vector<String> &keywords) const {
    auto count = size(!has_keywords);
    if (!Rust::nat_rust_argc_matches(count, expected, expected))
        env->raise("ArgumentError", "wrong number of arguments (given {}, expected {}{})", count, expected, argc_error_suffix(keywords));
}

void Args::ensure_argc_between(Env *env, size_t expected_low, size_t expected_high, bool has_keywords, std::initializer_list<const String> keywords) const {
    ensure_argc_between(env, expected_low, expected_high, has_keywords, keyword_names(keywords));
}

void Args::ensure_argc_between(Env *env, size_t expected_low, size_t expected_high, bool has_keywords, const Vector<String> &keywords) const {
    auto count = size(!has_keywords);
    if (!Rust::nat_rust_argc_matches(count, expected_low, expected_high))
        env->raise("ArgumentError", "wrong number of arguments (given {}, expected {}..{}{})", count, expected_low, expected_high, argc_error_suffix(keywords));
}

void Args::ensure_argc_at_least(Env *env, size_t expected, bool has_keywords, std::initializer_list<const String> keywords) const {
    ensure_argc_at_least(env, expected, has_keywords, keyword_names(keywords));
}

void Args::ensure_argc_at_least(Env *env, size_t expected, bool has_keywords, const Vector<String> &keywords) const {
    auto count = size(!has_keywords);
    if (!Rust::nat_rust_argc_matches(count, expected, SIZE_MAX))
        env->raise("ArgumentError", "wrong number of arguments (given {}, expected {}+{})", count, expected, argc_error_suffix(keywords));
}

void Args::check_keyword_args(Env *env, std::initializer_list<SymbolObject *> required_keywords, std::initializer_list<SymbolObject *> optional_keywords, KeywordRestType keyword_rest_type) const {
    check_keyword_args(env, Vector<SymbolObject *>(required_keywords), Vector<SymbolObject *>(optional_keywords), keyword_rest_type);
}

// Keep these layouts in sync with src/args.rs.
struct KeywordNames {
    SymbolObject *const *required;
    size_t required_len;
    SymbolObject *const *optional;
    size_t optional_len;
};

enum class KeywordError : uint32_t {
    None = 0,
    Missing,
    Forbidden,
    Unknown,
};

static_assert(static_cast<int>(Args::KeywordRestType::None) == 0
    && static_cast<int>(Args::KeywordRestType::Present) == 1
    && static_cast<int>(Args::KeywordRestType::Forbidden) == 2);

struct KeywordCheck {
    Env *env;
    HashObject *kwargs;
    std::vector<Value> invalid;
};

extern "C" bool nat_rust_keyword_declared(uint64_t, const KeywordNames *) noexcept;
extern "C" Rust::Status nat_rust_validate_keywords(KeywordCheck *, const KeywordNames *, Args::KeywordRestType, KeywordError *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_collect_missing_keyword(KeywordCheck *check, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (!check->kwargs || !check->kwargs->has_key(check->env, name))
            check->invalid.push_back(name);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_collect_unknown_keywords(KeywordCheck *check, const KeywordNames *names, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        for (auto &pair : *check->kwargs) {
            if (!nat_rust_keyword_declared(nat_llvm_pack(pair.key()), names))
                check->invalid.push_back(pair.key());
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" bool nat_rust_has_invalid_keywords(const KeywordCheck *check) noexcept {
    return !check->invalid.empty();
}

extern "C" bool nat_rust_has_keyword_entries(const KeywordCheck *check) noexcept {
    return check->kwargs && !check->kwargs->is_empty();
}

void Args::check_keyword_args(Env *env, const Vector<SymbolObject *> &required_keywords, const Vector<SymbolObject *> &optional_keywords, KeywordRestType keyword_rest_type) const {
    KeywordNames names { required_keywords.data(), required_keywords.size(), optional_keywords.data(), optional_keywords.size() };
    KeywordCheck check { env, keyword_hash(), {} };
    KeywordError diagnostic;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_validate_keywords(&check, &names, keyword_rest_type, &diagnostic, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);

    if (diagnostic == KeywordError::None)
        return;
    if (diagnostic == KeywordError::Forbidden)
        env->raise("ArgumentError", "no keywords accepted");

    auto &invalid = check.invalid;
    const char *kind = diagnostic == KeywordError::Missing ? "missing" : "unknown";
    if (invalid.size() == 1)
        env->raise("ArgumentError", "{} keyword: {}", kind, invalid.front().inspected(env));

    auto message = String::format("{} keywords: ", kind);
    message.append(invalid.front().inspected(env));
    for (size_t i = 1; i < invalid.size(); ++i) {
        message.append(", ");
        message.append(invalid[i].inspected(env));
    }
    env->raise("ArgumentError", std::move(message));
}

String Args::argc_error_suffix(const Vector<String> &keywords) const {
    if (keywords.is_empty())
        return "";
    auto kw_data = keywords.data();
    if (keywords.size() == 1)
        return String::format("; required keyword: {}", kw_data[0]);
    String out { "; required keywords: " };
    out.append(kw_data[0]);
    for (size_t i = 1; i < keywords.size(); i++) {
        out.append(", ");
        out.append(kw_data[i]);
    }
    return out;
}

Value *Args::data() const {
    return &tl_current_arg_stack->data()[m_cursor.start];
}

HashObject *Args::keyword_hash() const {
    if (!has_keyword_hash() || m_cursor.len == 0)
        return nullptr;

    auto hash = last();
    if (!hash.is_hash())
        return nullptr;

    return hash.as_hash();
}

HashObject *Args::pop_keyword_hash() {
    auto hash = keyword_hash();
    if (!hash)
        return nullptr;

    nat_rust_remove_keyword_arg(&m_cursor);
    return hash;
}

void Args::pop_empty_keyword_hash() {
    if (!has_keyword_hash())
        return;
    auto hash = keyword_hash();
    if (hash && hash->is_empty())
        pop_keyword_hash();
}

Value Args::keyword_arg(Env *env, SymbolObject *name) const {
    auto hash = keyword_hash();
    if (!hash)
        return Value::nil();
    return hash->get(env, name).value_or(Value::nil());
}

bool Args::keyword_arg_present(Env *env, SymbolObject *name) const {
    auto hash = keyword_hash();
    if (!hash)
        return false;
    return hash->get(env, name).has_value();
}

HashObject *Args::keyword_arg_rest(Env *env, std::initializer_list<SymbolObject *> without) const {
    return keyword_arg_rest(env, Vector<SymbolObject *>(without));
}

struct KeywordRestCursor {
    HashObject::iterator current;
    HashObject::iterator end;
};

extern "C" Rust::Status nat_rust_build_keyword_rest(Env *, KeywordRestCursor *, HashObject *result, SymbolObject *const *excluded, size_t excluded_len, std::exception_ptr *, uint64_t *) noexcept;

extern "C" bool nat_rust_keyword_rest_entry(KeywordRestCursor *cursor, uint64_t *key, uint64_t *value) noexcept {
    if (cursor->current == cursor->end)
        return false;
    *key = nat_llvm_pack(cursor->current->key());
    *value = nat_llvm_pack(cursor->current->val());
    return true;
}

extern "C" void nat_rust_keyword_rest_advance(KeywordRestCursor *cursor) noexcept {
    ++cursor->current;
}

extern "C" Rust::Status nat_rust_keyword_rest_insert(Env *env, HashObject *result, uint64_t key, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        result->put(env, nat_llvm_unpack(key), nat_llvm_unpack(value));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

HashObject *Args::keyword_arg_rest(Env *env, const Vector<SymbolObject *> &without) const {
    auto hash = keyword_hash();
    auto result = HashObject::create();
    if (!hash)
        return result;

    KeywordRestCursor cursor { hash->begin(), hash->end() };
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_build_keyword_rest(env, &cursor, result, without.data(), without.size(), &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}
}
