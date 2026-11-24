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

StringObject *SymbolObject::to_s(Env *env) {
    StringObject *result = nullptr;
    if (m_encoding == nullptr) {
        result = StringObject::create(m_name);
    } else {
        result = StringObject::create(m_name, m_encoding);
    }
    result->set_chilled(StringObject::Chilled::Symbol);
    return result;
}

StringObject *SymbolObject::inspect(Env *env) {
    StringObject *string = StringObject::create(":");

    if (is_invalid_name()) {
        auto quoted = StringObject::create(m_name)->inspect(env);
        string->append(quoted);
    } else {
        string->append(m_name);
    }
    return string;
}

String SymbolObject::dbg_inspect(int indent) const {
    return String::format("<SymbolObject {h} name=\"{}\">", this, m_name);
}

Value SymbolObject::eqtilde(Env *env, Value other) {
    other.assert_type(env, Object::Type::Regexp, "Regexp");
    return other.as_regexp()->eqtilde(env, this);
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
    auto str1 = to_s(env);
    auto str2 = other.to_s(env);
    str1 = str1->send(env, "downcase"_s, { "ascii"_s }).as_string();
    str2 = str2->send(env, "downcase"_s, { "ascii"_s }).as_string();
    return str1->cmp(env, Value(str2));
}

Value SymbolObject::is_casecmp(Env *env, Value other) {
    if (!other.is_symbol()) return Value::nil();
    // other.assert_type(env, Object::Type::Symbol, "Symbol");
    auto str1 = to_s(env);
    auto str2 = other.to_s(env);
    str1 = str1->send(env, "downcase"_s, { "ascii"_s }).as_string();
    str2 = str2->send(env, "downcase"_s, { "ascii"_s }).as_string();
    if (str1->string() == str2->string())
        return Value::True();
    return Value::False();
}

ProcObject *SymbolObject::to_proc(Env *env) {
    OwnedPtr<Env> block_env { Env::create() };
    block_env->var_set("name", 0, true, this);
    static const ParamDescriptor params[] = {
        { ParamKind::Req, nullptr },
        { ParamKind::Rest, nullptr },
        { ParamKind::End, nullptr },
    };
    Block *proc_block = Block::create(std::move(block_env), this, SymbolObject::to_proc_block_fn, -2, false, Block::BlockType::Lambda, params);
    return ProcObject::create(proc_block);
}

Value SymbolObject::to_proc_block_fn(Env *env, Value self_value, Args &&args, Block *block) {
    args.ensure_argc_at_least(env, 1);
    SymbolObject *name_obj = env->outer()->var_get("name", 0).as_symbol();
    assert(name_obj);
    auto receiver = args.shift(env, true);
    return receiver.public_send(env, name_obj, std::move(args));
}

Value SymbolObject::cmp(Env *env, Value other_value) {
    if (!other_value.is_symbol()) return Value::nil();
    SymbolObject *other = other_value.as_symbol();
    return Value::integer(m_name.cmp(other->m_name));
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

Value SymbolObject::match(Env *env, Value other, Block *block) const {
    other.assert_type(env, Object::Type::Regexp, "Regexp");
    return other.as_regexp()->match(env, name(env), {}, block);
}

bool SymbolObject::has_match(Env *env, Value other, Optional<Value> start) const {
    other.assert_type(env, Object::Type::Regexp, "Regexp");
    return other.as_regexp()->has_match(env, name(env), start.value_or(Value::nil()));
}

Value SymbolObject::name(Env *env) const {
    SymbolObject *symbol = intern(m_name);
    if (!symbol->m_string) {
        symbol->m_string = symbol->to_s(env);
        symbol->m_string->freeze();
    }
    return symbol->m_string;
}
Value SymbolObject::ref(Env *env, Value index_obj, Optional<Value> length_obj) {
    // The next line worked in nearly every case, except it did not set `$~`
    // return to_s(env).send(env, intern("[]"), { index_obj, length_obj });
    return to_s(env)->ref(env, index_obj, length_obj);
}

}
