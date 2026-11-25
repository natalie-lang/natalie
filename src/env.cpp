#include <stdarg.h>

#include "natalie.hpp"
#include "natalie/array_storage.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstddef>
#include <type_traits>

namespace Natalie {

static_assert(std::is_standard_layout_v<Rust::EnvReferences>);
static_assert(sizeof(Rust::EnvReferences) == 112);
static_assert(alignof(Rust::EnvReferences) == 8);
static_assert(offsetof(Rust::EnvReferences, match) == 72);
static_assert(offsetof(Rust::EnvReferences, has_match) == 104);
static_assert(sizeof(Rust::EnvLocation) == 24);
static_assert(offsetof(Rust::EnvLocation, transparent) == 16);

extern "C" void nat_rust_init_env_references(Rust::EnvReferences *, Env *) noexcept;
extern "C" void nat_rust_capture_env_references(Rust::EnvReferences *, const Rust::EnvReferences *) noexcept;
extern "C" ExceptionObject *nat_rust_find_env_exception(const Rust::EnvReferences *) noexcept;
extern "C" Rust::Status nat_rust_prepare_exception(Env *, ExceptionObject *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" const Method *nat_rust_env_current_method(Env *) noexcept;
extern "C" Block *nat_rust_env_nearest_block(Env *) noexcept;
extern "C" Env *nat_rust_env_non_block_frame(Env *) noexcept;
extern "C" uint64_t nat_rust_env_last_match(Env *, bool *present) noexcept;
extern "C" void nat_rust_env_set_last_match(Env *, uint64_t match) noexcept;
extern "C" void nat_rust_env_propagate_last_match(Env *) noexcept;
extern "C" void nat_rust_share_match_scope(Env *, Env *) noexcept;
extern "C" uint64_t nat_rust_env_var_get(const Rust::EnvReferences *, size_t index) noexcept;
extern "C" Rust::Status nat_rust_env_var_set(Rust::EnvReferences *, size_t index, bool allocate, uint64_t value, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_array_storage(const ArrayStorage *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_trace_env_references(const Rust::EnvReferences *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

Env::Env()
    : Env { nullptr } { }

Env::Env(Env *outer) {
    nat_rust_init_env_references(&m_references, outer);
}

Env::Env(const Env &other)
    : m_file { other.m_file }
    , m_line { other.m_line }
    , m_code_location_transparent { other.m_code_location_transparent } {
    nat_rust_capture_env_references(&m_references, &other.m_references);
}

extern "C" const Rust::EnvReferences *nat_rust_env_references(const Env *env) noexcept {
    return &env->m_references;
}

extern "C" void nat_rust_env_read_location(Env *env, Rust::EnvLocation *location) noexcept {
    *location = { env->file(), env->line(), env->m_code_location_transparent, env->is_main() };
}

using namespace TM;

thread_local ExceptionObject *tl_current_exception = nullptr;

class LocalVariables : public Cell {
public:
    explicit LocalVariables(size_t size)
        : m_values { size } {
        m_values.set_size(size, Value::nil());
    }

    ArrayStorage *storage() { return &m_values; }

    void visit_children(Visitor &visitor) const override {
        std::exception_ptr native_exception;
        uint64_t payload = 0;
        auto status = nat_rust_trace_array_storage(&m_values, &visitor, &native_exception, &payload);
        Rust::unwrap(status, payload, native_exception);
    }

    String dbg_inspect(int indent = 0) const override {
        return String::format("<LocalVariables {h} size={}>", this, m_values.size());
    }

private:
    ArrayStorage m_values;
};

extern "C" ArrayStorage *nat_rust_local_variables_storage(LocalVariables *variables) noexcept {
    return variables->storage();
}

extern "C" Rust::Status nat_rust_new_local_variables(size_t size, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return reinterpret_cast<uintptr_t>(new LocalVariables { size }); }, native_exception, payload);
}

void Env::build_vars(size_t size) {
    m_references.vars = new LocalVariables { size };
}

bool Env::global_defined(SymbolObject *name) {
    return GlobalEnv::the()->global_defined(this, name);
}

Value Env::global_get(SymbolObject *name) {
    return GlobalEnv::the()->global_get(this, name);
}

Value Env::global_set(SymbolObject *name, Object *obj, bool readonly) {
    return GlobalEnv::the()->global_set(this, name, obj ? Value(obj) : Optional<Value>(), readonly);
}

Value Env::global_set(SymbolObject *name, Optional<Value> val, bool readonly) {
#ifdef NAT_GC_GUARD
    if (val)
        NAT_GC_GUARD_VALUE(val.value());
#endif
    return GlobalEnv::the()->global_set(this, name, val, readonly);
}

Value Env::global_alias(SymbolObject *new_name, SymbolObject *old_name) {
    return GlobalEnv::the()->global_alias(this, new_name, old_name);
}

// Return the file separator `$,` or nil
Value Env::output_file_separator() {
    return global_get("$,"_s);
}

// Return the record separator `$\` or nil
Value Env::output_record_separator() {
    return global_get("$\\"_s);
}

// Return the last line `$_` or nil
Value Env::last_line() {
    return global_get("$_"_s);
}

Value Env::set_last_line(Value val) {
    return global_set("$_"_s, val);
}

Value Env::set_last_lineno(Value val) {
    return global_set("$."_s, val);
}

const Method *Env::current_method() {
    return nat_rust_env_current_method(this);
}

Block *Env::nearest_block(bool allow_null) {
    auto *block = nat_rust_env_nearest_block(this);
    if (!block && !allow_null)
        raise("LocalJumpError", "no block given");
    return block;
}

void Env::raise(ClassObject *klass, StringObject *message) {
    ExceptionObject *exception = ExceptionObject::create(klass, message);
    this->raise_exception(exception);
}

void Env::raise(ClassObject *klass, String message) {
    raise(klass, StringObject::create(std::move(message)));
}

void Env::raise(const char *class_name, String message) {
    ClassObject *klass = GlobalEnv::the()->Object()->const_fetch(SymbolObject::intern(class_name)).as_class();
    ExceptionObject *exception = ExceptionObject::create(klass, StringObject::create(std::move(message)));
    this->raise_exception(exception);
}

void Env::raise_exception(ExceptionObject *exception) {
    prepare_exception(exception);
    throw exception;
}

extern "C" Rust::Status nat_rust_env_prepare_raised_exception(Env *env, ExceptionObject *exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    tl_current_exception = exception;

    // Keep the frame visible to GC while Rust captures a backtrace.
    Env *volatile owner = env;
    auto status = nat_rust_prepare_exception(env, exception, native_exception, payload);
    static_cast<void>(owner);
    return status;
}

void Env::prepare_exception(ExceptionObject *exception) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_env_prepare_raised_exception(this, exception, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_rust_env_capture_backtrace(Env *env, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return reinterpret_cast<uintptr_t>(env->backtrace()); }, native_exception, payload);
}

void Env::raise_key_error(Value receiver, Value key) {
    auto message = StringObject::create(String::format("key not found: {}", key.inspected(this)));
    auto key_error_class = GlobalEnv::the()->Object()->const_fetch("KeyError"_s).as_class();
    ExceptionObject *exception = ExceptionObject::create(key_error_class, message);
    exception->ivar_set(this, "@receiver"_s, receiver);
    exception->ivar_set(this, "@key"_s, key);
    this->raise_exception(exception);
}

void Env::raise_local_jump_error(Value exit_value, LocalJumpErrorType type, nat_int_t break_point) {
    throw prepare_local_jump_error(exit_value, type, break_point);
}

ExceptionObject *Env::prepare_local_jump_error(Value exit_value, LocalJumpErrorType type, nat_int_t break_point) {
    auto message = StringObject::create(type == LocalJumpErrorType::Return ? "unexpected return" : "break from proc-closure");
    auto lje_class = find_top_level_const(this, "LocalJumpError"_s).as_class();
    ExceptionObject *exception = ExceptionObject::create(lje_class, message);
    exception->set_local_jump_error_type(type);
    exception->ivar_set(this, "@exit_value"_s, exit_value);
    if (break_point != 0)
        exception->set_break_point(break_point);
    if (type == LocalJumpErrorType::Break)
        assert(this_block());
    prepare_exception(exception);
    return exception;
}

void Env::raise_errno() {
    auto SystemCallError = find_top_level_const(this, "SystemCallError"_s);
    ExceptionObject *error = SystemCallError.send(this, "exception"_s, { Value::integer(errno) }).as_exception();
    raise_exception(error);
}

void Env::raise_errno(int err) {
    auto SystemCallError = find_top_level_const(this, "SystemCallError"_s);
    ExceptionObject *error = SystemCallError.send(this, "exception"_s, { Value::integer(err) }).as_exception();
    raise_exception(error);
}

void Env::raise_errno(StringObject *detail) {
    auto SystemCallError = find_top_level_const(this, "SystemCallError"_s);
    ExceptionObject *error = SystemCallError.send(this, "exception"_s, { detail, Value::integer(errno) }).as_exception();
    raise_exception(error);
}

void Env::raise_invalid_byte_sequence_error(const EncodingObject *encoding) {
    auto name = encoding->name()->string();
    raise("ArgumentError", "invalid byte sequence in {}", name);
}

static String missing_method_receiver_label(Env *env, Value receiver) {
    String inspect_module;
    if (receiver.is_nil() || receiver.is_true() || receiver.is_false()) {
        inspect_module = receiver.inspected(env);
    } else if (receiver.is_integer()) {
        inspect_module = String::format("an instance of {}", receiver.klass()->inspect_module());
    } else if (receiver->is_main_object()) {
        inspect_module = "main";
    } else if (receiver.is_class()) {
        inspect_module = String::format("class {}", receiver.inspected(env));
    } else if (receiver.is_module()) {
        inspect_module = String::format("module {}", receiver.inspected(env));
    } else {
        inspect_module = String::format("an instance of {}", receiver.klass()->inspect_module());
    }
    return inspect_module;
}

extern "C" Rust::Status nat_rust_new_missing_method_exception(Env *env, uint64_t bits, SymbolObject *name, const Args *args, const char *prefix, const char *preposition, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto receiver = nat_llvm_unpack(bits);
        auto label = missing_method_receiver_label(env, receiver);
        auto message = String::format("{} '{}' {} {}", prefix, name->string(), preposition, label);
        auto error_class = find_top_level_const(env, "NoMethodError"_s);
        auto kwargs = HashObject::create(env, { "receiver"_s, receiver });
        auto status = Object::new_checked(env, error_class, Args { { StringObject::create(std::move(message)), name, args->to_array(), kwargs }, true }, nullptr, native_exception, payload);
        if (status == Rust::Status::Ok)
            *payload = reinterpret_cast<uintptr_t>(nat_llvm_unpack(*payload).as_exception());
        return status;
    },
        native_exception, payload);
}

void Env::raise_name_error(SymbolObject *name, String message) {
    auto NameError = find_top_level_const(this, "NameError"_s).as_class();
    ExceptionObject *exception = ExceptionObject::create(NameError, StringObject::create(std::move(message)));
    exception->ivar_set(this, "@name"_s, name);
    this->raise_exception(exception);
}

void Env::raise_name_error(StringObject *name, String message) {
    auto NameError = find_top_level_const(this, "NameError"_s).as_class();
    ExceptionObject *exception = ExceptionObject::create(NameError, StringObject::create(std::move(message)));
    exception->ivar_set(this, "@name"_s, name);
    this->raise_exception(exception);
}

void Env::raise_not_comparable_error(Value lhs, Value rhs) {
    String lhs_class = lhs.klass()->inspect_module();
    String rhs_inspect;
    if (rhs.is_integer() || rhs.is_float() || rhs.is_falsey()) {
        rhs_inspect = rhs.inspected(this);
    } else {
        rhs_inspect = rhs.klass()->inspect_module();
    }

    String message = String::format("comparison of {} with {} failed", lhs_class, rhs_inspect);
    raise("ArgumentError", std::move(message));
}

void Env::raise_type_error(const Value obj, const char *expected) {
    if (obj.is_nil()) {
        auto lowercase_expected = StringObject::create(expected);
        lowercase_expected->downcase_in_place(this);
        raise("TypeError", "no implicit conversion from nil to {}", lowercase_expected->string());
    } else {
        raise("TypeError", "no implicit conversion of {} into {}", obj.klass()->inspect_module(), expected);
    }
}

// This is the same as Env::raise_type_error, but with more consistent error messages.
// We need both methods because CRuby is inconsistent. :-(
void Env::raise_type_error2(const Value obj, const char *expected) {
    if (obj.is_nil())
        raise("TypeError", "no implicit conversion of nil into {}", expected);
    else if (obj.is_true())
        raise("TypeError", "no implicit conversion of true into {}", expected);
    else if (obj.is_false())
        raise("TypeError", "no implicit conversion of false into {}", expected);
    else
        raise("TypeError", "no implicit conversion of {} into {}", obj.klass()->inspect_module(), expected);
}

void Env::warn(String message) {
    Value _stderr = global_get("$stderr"_s);
    message = String::format("warning: {}", message);

    if (m_file && m_line) {
        message = String::format("{}:{}: {}", m_file, m_line, message);
    }

    _stderr.send(this, "puts"_s, { StringObject::create(std::move(message)) });
}

void Env::ensure_block_given(Block *block) {
    if (!block) {
        raise("ArgumentError", "called without a block");
    }
}

void Env::ensure_no_missing_keywords(HashObject *kwargs, std::initializer_list<const String> names) {
    if (std::empty(names))
        return;
    Vector<SymbolObject *> missing;
    for (auto name : names) {
        auto symbol = SymbolObject::intern(name);
        if (!kwargs || !kwargs->has_key(this, symbol))
            missing.push(symbol);
    }
    if (missing.is_empty())
        return;
    if (missing.size() == 1)
        raise("ArgumentError", "missing keyword: {}", missing[0]->inspected(this));
    String message { "missing keywords: " };
    message.append(missing[0]->inspected(this));
    for (size_t i = 1; i < missing.size(); i++) {
        message.append(", ");
        message.append(missing[i]->inspected(this));
    }
    raise("ArgumentError", std::move(message));
}

void Env::ensure_no_extra_keywords(HashObject *kwargs) {
    if (!kwargs || kwargs->is_empty())
        return;
    auto it = kwargs->begin();
    if (kwargs->size() == 1)
        raise("ArgumentError", "unknown keyword: {}", it->key().inspected(this));
    String message { "unknown keywords: " };
    message.append(it->key().inspected(this));
    for (it++; it != kwargs->end(); it++) {
        message.append(", ");
        message.append(it->key().inspected(this));
    }
    raise("ArgumentError", std::move(message));
}

Value Env::last_match() {
    return nat_llvm_unpack(nat_rust_env_last_match(this, nullptr));
}

void Env::share_match_scope(Env *captured) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    nat_rust_share_match_scope(captured, this);
}

extern "C" Rust::FiberMatchScopes *nat_rust_current_match_scopes() noexcept {
    auto *fiber = tl_current_thread ? FiberObject::current() : nullptr;
    return fiber ? fiber->match_scopes() : nullptr;
}

extern "C" void nat_rust_match_scope_lock() noexcept {
    g_gc_recursive_mutex.lock();
}

extern "C" void nat_rust_match_scope_unlock() noexcept {
    g_gc_recursive_mutex.unlock();
}

bool Env::has_last_match() {
    bool present;
    nat_rust_env_last_match(this, &present);
    return present;
}

void Env::set_last_match(MatchDataObject *match) {
    nat_rust_env_set_last_match(this, nat_llvm_pack(match ? Value(match) : Value::nil()));
}

void Env::propagate_last_match_to_caller() {
    nat_rust_env_propagate_last_match(this);
}

Value Env::exception_object() {
    auto e = exception();
    if (!e)
        return Value::nil();
    return e;
}

ExceptionObject *Env::exception() {
    return nat_rust_find_env_exception(&m_references);
}

Backtrace *Env::backtrace() {
    return Backtrace::capture(this);
}

Value Env::var_get(const char *name, size_t index) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return nat_llvm_unpack(nat_rust_env_var_get(&m_references, index));
}

Value Env::var_set(const char *name, size_t index, bool allocate, Value val) {
    NAT_GC_GUARD_VALUE(val);
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);

    // The Rust call can allocate a local cell while borrowing our payload.
    Env *volatile owner = this;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_env_var_set(&m_references, index, allocate, nat_llvm_pack(val), &native_exception, &payload);
    static_cast<void>(owner);
    if (!Rust::unwrap(status, payload, native_exception)) {
        printf("Tried to set a variable without first allocating space for it.\n");
        abort();
    }
    return val;
}

Env *Env::non_block_env() {
    return nat_rust_env_non_block_frame(this);
}

void Env::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_env_references(&m_references, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}
}
