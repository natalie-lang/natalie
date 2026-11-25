#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include "tm/owned_ptr.hpp"

namespace Natalie {

extern "C" EncodingObject *nat_rust_default_symbol_encoding(bool ascii) noexcept {
    return EncodingObject::get(ascii ? Encoding::US_ASCII : Encoding::UTF_8);
}

extern "C" bool nat_rust_symbol_allows_non_ascii(EncodingObject *encoding) noexcept {
    return encoding
        && encoding->num() != Encoding::ASCII_8BIT
        && encoding->is_ascii_compatible()
        && !encoding->is_dummy();
}

extern "C" Rust::Status nat_rust_create_interned_symbol(const char *bytes, size_t length, EncodingObject *encoding, SymbolNameType type, const char **stored_bytes, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        String name(bytes, length);
        auto *symbol = new SymbolObject { std::move(name), encoding, type };
        *stored_bytes = symbol->string().c_str();
        return nat_llvm_pack(symbol);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_intern_symbol(const char *, size_t, EncodingObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_all_symbols(std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_visit_symbols(Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

SymbolObject *SymbolObject::intern(const char *name, size_t length, EncodingObject *encoding) {
    assert(name);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_intern_symbol(name, length, encoding, &native_exception, &payload);
    return reinterpret_cast<SymbolObject *>(Rust::unwrap(status, payload, native_exception));
}

SymbolObject *SymbolObject::intern(const String &name, EncodingObject *encoding) {
    return intern(name.c_str(), name.size(), encoding);
}

ArrayObject *SymbolObject::all_symbols(Env *) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_all_symbols(&native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_array();
}

void SymbolObject::visit_all_symbols(Visitor &visitor) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_visit_symbols(&visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

// Keep this C ABI enum in sync with SymbolString in symbol_object.rs.
enum class SymbolString : uint8_t {
    Chilled,
    Frozen,
    QuoteSource,
};

extern "C" const char *nat_rust_symbol_bytes(const SymbolObject *symbol, size_t *length) noexcept {
    *length = symbol->string().size();
    return symbol->string().c_str();
}

extern "C" bool nat_rust_symbol_needs_quotes(const SymbolObject *symbol) noexcept {
    return symbol->is_invalid_name();
}

extern "C" Rust::Status nat_rust_create_symbol_string(const SymbolObject *symbol, SymbolString kind, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *encoding = kind == SymbolString::QuoteSource ? nullptr : symbol->encoding(nullptr);
        auto *string = encoding ? StringObject::create(symbol->string(), encoding) : StringObject::create(symbol->string());
        if (kind == SymbolString::Chilled)
            string->set_chilled(StringObject::Chilled::Symbol);
        else if (kind == SymbolString::Frozen)
            string->freeze();
        return nat_llvm_pack(string);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_symbol_to_s(const SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_symbol_inspect(Env *, const SymbolObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_symbol_name(const SymbolObject *, StringObject **, std::exception_ptr *, uint64_t *) noexcept;
extern "C" uint64_t nat_rust_compare_symbols(const SymbolObject *, uint64_t) noexcept;
extern "C" bool nat_rust_symbol_is_empty(const SymbolObject *) noexcept;

StringObject *SymbolObject::to_s(Env *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_symbol_to_s(this, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_string();
}

StringObject *SymbolObject::inspect(Env *env) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_symbol_inspect(env, this, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_string();
}

String SymbolObject::dbg_inspect(int indent) const {
    return String::format("<SymbolObject {h} name=\"{}\">", this, m_name);
}

SymbolObject *SymbolObject::succ(Env *env) {
    auto string = to_s(env);
    string = string->send(env, "succ"_s).as_string();
    return string->to_symbol(env);
}

SymbolObject *SymbolObject::upcase(Env *env) {
    auto string = to_s(env);
    string = string->send(env, "upcase"_s).as_string();
    return string->to_symbol(env);
}

SymbolObject *SymbolObject::downcase(Env *env) {
    auto string = to_s(env);
    string = string->send(env, "downcase"_s).as_string();
    return string->to_symbol(env);
}

SymbolObject *SymbolObject::swapcase(Env *env) {
    auto string = to_s(env);
    string = string->send(env, "swapcase"_s).as_string();
    return string->to_symbol(env);
}

SymbolObject *SymbolObject::capitalize(Env *env) {
    auto string = to_s(env);
    string = string->send(env, "capitalize"_s).as_string();
    return string->to_symbol(env);
}
Value SymbolObject::casecmp(Env *env, Value other) {
    if (!other.is_symbol()) return Value::nil();
    return to_s(env)->casecmp(env, other.as_symbol()->to_s(env));
}

Value SymbolObject::is_casecmp(Env *env, Value other) {
    if (!other.is_symbol()) return Value::nil();
    return to_s(env)->is_casecmp(env, other.as_symbol()->to_s(env));
}

extern "C" Rust::Status nat_rust_symbol_to_proc(uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_call_symbol_proc(Env *, SymbolObject *, Args *, Block *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_create_symbol_proc(uint64_t symbol, int arity, const ParamDescriptor *parameters, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto name = nat_llvm_unpack(symbol);
        OwnedPtr<Env> closure { Env::create() };
        closure->var_set("name", 0, true, name);
        auto body = [](Env *env, Value, Args &&args, Block *block, std::exception_ptr *exception, uint64_t *result) noexcept {
            return Rust::capture_status([&] {
                auto *name = env->outer()->var_get("name", 0).as_symbol();
                return nat_rust_call_symbol_proc(env, name, &args, block, exception, result);
            },
                exception, result);
        };
        auto *block = Block::create(std::move(closure), name, nullptr, arity, false, Block::BlockType::Lambda, parameters, body);
        return nat_llvm_pack(ProcObject::create(block));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_symbol_proc_no_receiver(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("ArgumentError", "no receiver given");
    },
        native_exception, payload);
}

ProcObject *SymbolObject::to_proc(Env *) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_symbol_to_proc(nat_llvm_pack(this), &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception)).as_proc();
}

Rust::Status SymbolObject::to_proc_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_is(env, 0);
        return nat_rust_symbol_to_proc(nat_llvm_pack(self), native_exception, payload);
    },
        native_exception, payload);
}

Value SymbolObject::cmp(Env *, Value other) {
    return nat_llvm_unpack(nat_rust_compare_symbols(this, nat_llvm_pack(other)));
}

bool SymbolObject::is_empty() {
    return nat_rust_symbol_is_empty(this);
}

bool SymbolObject::start_with(Env *env, Args &&args) {
    return to_s(env)->start_with(env, std::move(args));
}

bool SymbolObject::end_with(Env *env, Args &&args) {
    return to_s(env)->end_with(env, std::move(args));
}

Value SymbolObject::length(Env *env) {
    return to_s(env)->size(env);
}

// Keep this C ABI enum in sync with SymbolMatch in symbol_object.rs.
enum class SymbolMatch : uint8_t {
    Index,
    Match,
    Predicate,
};

extern "C" Rust::Status nat_rust_match_symbol(Env *, SymbolObject *, uint64_t, uint64_t, bool, SymbolMatch, Block *, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status match_symbol(Env *env, Value self, Args &&args, SymbolMatch operation, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (operation == SymbolMatch::Index) {
            args.ensure_argc_is(env, 1);
        } else {
            args.ensure_argc_between(env, 1, 2);
        }

        return nat_rust_match_symbol(env, self.as_symbol(), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, operation, block, native_exception, payload);
    },
        native_exception, payload);
}

Rust::Status SymbolObject::eqtilde_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return match_symbol(env, self, std::move(args), SymbolMatch::Index, nullptr, native_exception, payload);
}

Rust::Status SymbolObject::match_checked(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return match_symbol(env, self, std::move(args), SymbolMatch::Match, block, native_exception, payload);
}

Rust::Status SymbolObject::has_match_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return match_symbol(env, self, std::move(args), SymbolMatch::Predicate, nullptr, native_exception, payload);
}

extern "C" Rust::Status nat_rust_get_symbol_name(Env *env, const SymbolObject *symbol, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(symbol->name(env)); }, native_exception, payload);
}

extern "C" Rust::Status nat_rust_symbol_match_reverse(Env *env, uint64_t pattern, uint64_t subject, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(pattern).send(env, "=~"_s, { nat_llvm_unpack(subject) }));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_symbol_match_string_error(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "type mismatch: String given");
    },
        native_exception, payload);
}

Value SymbolObject::name(Env *) const {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_symbol_name(this, &m_string, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

extern "C" Rust::Status nat_rust_slice_symbol(Env *, SymbolObject *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

Rust::Status SymbolObject::ref_checked(Env *env, Value self, Args &&args, Block *, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        args.ensure_argc_between(env, 1, 2);
        return nat_rust_slice_symbol(env, self.as_symbol(), nat_llvm_pack(args[0]), nat_llvm_pack(args.at(1, Value::nil())), args.size() == 2, native_exception, payload);
    },
        native_exception, payload);
}

}
