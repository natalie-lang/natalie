#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"
#include <cstddef>

using namespace Natalie;

static_assert(sizeof(ParamDescriptor) == 16 && offsetof(ParamDescriptor, name) == 8);
static_assert(static_cast<int>(ParamKind::Req) == 1 && static_cast<int>(ParamKind::Opt) == 2
    && static_cast<int>(ParamKind::Rest) == 3 && static_cast<int>(ParamKind::KeyReq) == 4
    && static_cast<int>(ParamKind::Key) == 5 && static_cast<int>(ParamKind::KeyRest) == 6
    && static_cast<int>(ParamKind::NoKey) == 7 && static_cast<int>(ParamKind::Block) == 8);

extern "C" uint64_t nat_llvm_integer(const char *digits) {
    return nat_llvm_pack(Value::integer(TM::String(digits)));
}

extern "C" uint64_t nat_llvm_float(double number) {
    return nat_llvm_pack(float_new(number));
}

extern "C" Rust::Status nat_rust_load_string_literal(Env *, const char *, uint64_t, const char *, int, StringObject **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" EncodingObject *nat_rust_encoding_named(const char *) noexcept;

extern "C" Rust::Status nat_rust_create_literal_string(Env *env, const char *bytes, uint64_t size, const char *encoding_name, int status, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto encoding = nat_rust_encoding_named(encoding_name);
        auto string = StringObject::create(bytes, size, encoding);
        if (status == 1)
            string->set_chilled(StringObject::Chilled::String);
        else if (status == 2)
            string->freeze();
        return nat_llvm_pack(string);
    },
        native_exception, payload);
}

extern "C" uint64_t nat_llvm_string(Env *env, const char *bytes, uint64_t size, const char *encoding_name, int status, StringObject **cache) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto result = nat_rust_load_string_literal(env, bytes, size, encoding_name, status, cache, &native_exception, &payload);
    return Rust::unwrap(result, payload, native_exception);
}

extern "C" uint64_t nat_llvm_symbol(const char *name, uint64_t size) {
    return nat_llvm_pack(SymbolObject::intern(name, size));
}

extern "C" uint64_t nat_llvm_array(uint64_t count, const uint64_t *items) {
    auto array = ArrayObject::create();
    for (uint64_t i = 0; i < count; ++i)
        array->push(nat_llvm_unpack(items[i]));
    return nat_llvm_pack(array);
}

extern "C" uint64_t nat_llvm_object_class() {
    return nat_llvm_pack(GlobalEnv::the()->Object());
}

extern "C" Rust::Status nat_rust_hash_merge(Env *, Block *, HashObject *, bool, const Args *, size_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_const_checked(Env *env, uint64_t namespace_bits, uint64_t self_bits, const char *name, int strict, int raise, uint64_t *payload) {
    auto search = strict ? Object::ConstLookupSearchMode::Strict : Object::ConstLookupSearchMode::NotStrict;
    auto failure = raise ? Object::ConstLookupFailureMode::Raise : Object::ConstLookupFailureMode::ConstMissing;
    Optional<Value> result;
    std::exception_ptr native_exception;
    auto status = Object::const_find_with_autoload_checked(env, nat_llvm_unpack(namespace_bits), nat_llvm_unpack(self_bits), SymbolObject::intern(name), search, failure, &result, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    if (status == Rust::Status::Ok)
        *payload = nat_llvm_pack(result.value());
    return status;
}

using ArgFrameCallback = Rust::Status (*)(void *, size_t, size_t, bool, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_with_args(size_t, const Rust::ArgsSource *, bool, void *, ArgFrameCallback, std::exception_ptr *, uint64_t *) noexcept;

template <typename Operation>
static Rust::Status with_args(size_t argc, const Rust::ArgsSource &source, bool keywords, Operation operation, uint64_t *payload) {
    auto invoke = [](void *context, size_t start, size_t size, bool has_keywords, std::exception_ptr *native_exception, uint64_t *result) noexcept {
        return Rust::capture_status([&] {
            auto args = Args::borrow_stack_frame(start, size, has_keywords);
            return (*static_cast<Operation *>(context))(std::move(args), result);
        },
            native_exception, result);
    };
    std::exception_ptr native_exception;
    auto status = nat_rust_with_args(argc, &source, keywords, &operation, invoke, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

template <typename Operation>
static Rust::Status with_array_args(uint64_t array, bool keywords, Operation operation, uint64_t *payload) {
    auto values = nat_llvm_unpack(array).as_array();
    return with_args(values->size(), { Rust::ArgsSource::Kind::Array, values }, keywords, operation, payload);
}

template <typename Operation>
static Rust::Status checked_send(Operation operation, uint64_t *payload) {
    return Rust::capture_ruby_exit([&] {
        Rust::CheckedExit exit;
        auto result = operation(&exit);
        *payload = exit.status == Rust::Status::Ok ? result : exit.payload;
        return exit.status;
    },
        payload);
}

static uint64_t llvm_send(Env *env, uint64_t self, uint64_t receiver, const char *name, Args &&args, bool public_only, uint64_t block, bool setter, Rust::CheckedExit *exit) {
    auto assigned = setter ? args.last() : Value::nil();
    auto target = nat_llvm_unpack(receiver);
    auto symbol = SymbolObject::intern(name);
    auto passed_block = to_block(env, nat_llvm_unpack(block));
    auto value = public_only
        ? target.public_send(env, symbol, std::move(args), passed_block, nat_llvm_unpack(self), exit)
        : target.send(env, symbol, std::move(args), passed_block, exit);
    return nat_llvm_pack(setter ? assigned : value);
}

extern "C" Rust::Status nat_llvm_send_checked(Env *env, uint64_t self, uint64_t receiver, const char *name, uint64_t argc, const uint64_t *argv, int public_only, int keywords, const char *file, uint64_t line, uint64_t block, uint64_t *payload) {
    env->set_file(file);
    env->set_line(line);
    auto dispatch = [&](Args &&args, uint64_t *result) {
        return checked_send([&](auto *exit) { return llvm_send(env, self, receiver, name, std::move(args), public_only, block, false, exit); }, result);
    };
    return with_args(argc, { Rust::ArgsSource::Kind::Tagged, argv }, keywords, dispatch, payload);
}

extern "C" void nat_llvm_set_zero(Env *env, const char *path) {
    env->global_set("$0"_s, StringObject::create(path));
}

extern "C" void nat_llvm_set_location(Env *env, const char *file, uint64_t line) {
    env->set_file(file);
    env->set_line(line);
}

extern "C" void nat_llvm_warn(Env *env, uint64_t self_bits, const char *message, int verbose) {
    if (verbose && !GlobalEnv::the()->is_verbose())
        return;
    nat_llvm_unpack(self_bits).send(env, "warn"_s, { StringObject::create(message) });
}

// A captured environment holds the callback separately from Ruby local slots.
// This keeps the C++ calling convention inside the precompiled bridge.
using LlvmCheckedFn = Rust::Status (*)(Env *, uint64_t, Args *, Block *, uint64_t *);

enum class BlockJump : uint32_t {
    Propagate = 0,
    Redo = 1,
    Return = 2,
};

extern "C" BlockJump nat_rust_block_jump(uint64_t, int64_t, int64_t) noexcept;

static Rust::Status llvm_checked_block_callback(Env *env, Value self, Args &&args, Block *block, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        auto address = env->outer()->var_get("llvm_callback", 0).integer().to_nat_int_t();
        auto fn = reinterpret_cast<LlvmCheckedFn>(address);
        auto status = Rust::capture_ruby_exit([&] { return fn(env, nat_llvm_pack(self), &args, block, payload); }, payload);
        if (status != Rust::Status::RubyException)
            return status;

        auto redo_point = env->outer()->var_get("llvm_redo", 2).integer().to_nat_int_t();
        auto return_point = env->outer()->var_get("llvm_return", 1).integer().to_nat_int_t();
        switch (nat_rust_block_jump(*payload, redo_point, return_point)) {
        case BlockJump::Redo:
            FiberObject::current()->set_redo_flag();
            *payload = NIL_VALUE;
            return Rust::Status::Ok;
        case BlockJump::Return:
            *payload = nat_llvm_pack(reinterpret_cast<ExceptionObject *>(*payload)->ivar_get(env, "@exit_value"_s));
            return Rust::Status::Ok;
        case BlockJump::Propagate:
            break;
        }
        return status;
    },
        native_exception, payload);
}

static Value llvm_checked_callback(Env *env, Value self, Args &&args, Block *block) {
    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = llvm_checked_block_callback(env, self, std::move(args), block, &native_exception, &payload);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

static Block *llvm_block(Env *env, Value self, LlvmCheckedFn fn, int arity, bool capture, int64_t return_point, bool has_return = false, int64_t redo_point = 0, const ParamDescriptor *parameters = nullptr) {
    auto closure = Env::create(capture ? Env::create(*env) : nullptr);
    if (capture)
        env->share_match_scope(closure);
    // This environment holds adapter state, not an additional Ruby block.
    closure->set_code_location_transparent();
    closure->set_lexical_scope(env->lexical_scope());
    closure->set_file(env->file());
    closure->set_line(env->line());
    closure->build_vars(3);
    closure->var_set("llvm_callback", 0, true, Value::integer(reinterpret_cast<intptr_t>(fn)));
    closure->var_set("llvm_return", 1, true, Value::integer(return_point));
    closure->var_set("llvm_redo", 2, true, Value::integer(redo_point));
    return Block::create(*closure, self, llvm_checked_callback, arity, has_return, Block::BlockType::Proc, parameters, llvm_checked_block_callback);
}

extern "C" void nat_llvm_build_vars(Env *env, uint64_t count) {
    env->build_vars(count);
}

extern "C" void nat_llvm_grow_vars(Env *env, uint64_t count) {
    // var_set grows the shared local storage in place and preserves earlier slots.
    // Allocate before closures capture the environment, even for unset locals.
    if (count)
        env->var_set("llvm_local", count - 1, true, env->var_get("llvm_local", count - 1));
}

extern "C" void nat_llvm_autoload(Env *env, uint64_t self, const char *name, const char *path, LlvmCheckedFn fn) {
    auto receiver = nat_llvm_unpack(self);
    auto loader = llvm_block(env, receiver, fn, 0, false, 0);
    Object::const_set(env, receiver, SymbolObject::intern(name), loader, StringObject::create(path));
}

extern "C" Rust::Status nat_llvm_autoload_checked(Env *env, uint64_t self, const char *name, const char *path, LlvmCheckedFn fn, uint64_t *payload) {
    return Rust::capture_ruby_exit([&] {
        auto receiver = nat_llvm_unpack(self);
        auto *global = GlobalEnv::the();
        if (receiver == global->main_obj())
            receiver = global->Object();
        else if (!receiver.is_module())
            env->raise("TypeError", "{} is not a class/module", receiver.inspected(env));

        auto *loader = llvm_block(env, nat_llvm_unpack(self), fn, 0, false, 0);
        std::exception_ptr native_exception;
        auto status = receiver.as_module()->register_autoload_checked(env, SymbolObject::intern(name), loader, StringObject::create(path), &native_exception, payload);
        if (status == Rust::Status::NativeException)
            std::rethrow_exception(native_exception);
        return status;
    },
        payload);
}

// Each closure adds a callback environment between the invocation's locals
// and the captured Ruby environment. Copies share their local variable cell.
static Env *llvm_outer(Env *env, uint64_t depth) {
    while (depth--)
        env = env->outer()->outer();
    return env;
}

extern "C" uint64_t nat_llvm_var_get(Env *env, uint64_t depth, uint64_t index) {
    return nat_llvm_pack(llvm_outer(env, depth)->var_get("llvm_local", index));
}

extern "C" void nat_llvm_var_set(Env *env, uint64_t depth, uint64_t index, uint64_t value) {
    llvm_outer(env, depth)->var_set("llvm_local", index, true, nat_llvm_unpack(value));
}

extern "C" uint64_t nat_llvm_block_checked(Env *env, uint64_t self, LlvmCheckedFn fn, int arity, int64_t return_point, int has_return, int64_t redo_point, const ParamDescriptor *parameters, const char *file, uint64_t line) {
    auto result = llvm_block(env, nat_llvm_unpack(self), fn, arity, true, return_point, has_return, redo_point, parameters);
    result->env()->set_file(file);
    result->env()->set_line(line);
    return nat_llvm_pack(proc_from_block_maybe(result));
}

static Rust::Status llvm_install_method(Env *env, uint64_t target, const char *name, LlvmCheckedFn fn, int arity, const char *file, uint64_t line, int64_t return_point, const ParamDescriptor *parameters, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        env->set_file(file);
        env->set_line(line);
        auto self = nat_llvm_unpack(target);
        auto block = llvm_block(env, self, fn, arity, false, return_point, false, 0, parameters);
        return Object::define_block_method_checked(env, self, SymbolObject::intern(name), block, native_exception, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_llvm_install_method_checked(Env *env, uint64_t target, const char *name, LlvmCheckedFn fn, int arity, const char *file, uint64_t line, int64_t return_point, const ParamDescriptor *parameters, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = llvm_install_method(env, target, name, fn, arity, file, line, return_point, parameters, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" void nat_llvm_define_method_checked(Env *env, uint64_t target, const char *name, LlvmCheckedFn fn, int arity, const char *file, uint64_t line, int64_t return_point, const ParamDescriptor *parameters) {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = llvm_install_method(env, target, name, fn, arity, file, line, return_point, parameters, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" uint64_t nat_llvm_arg(Args *args, uint64_t index) {
    return nat_llvm_pack(args->at(index, Value::nil()));
}

extern "C" void nat_llvm_check_args(Env *env, Args *args, int64_t min, int64_t max, int keywords, uint64_t count, const uint64_t *names) {
    if (Rust::nat_rust_argc_matches(args->size(!keywords), min, max < 0 ? SIZE_MAX : static_cast<size_t>(max)))
        return;

    Vector<String> required;
    for (uint64_t i = 0; i < count; ++i)
        required.push(nat_llvm_unpack(names[i]).as_symbol()->string());
    if (max < 0)
        args->ensure_argc_at_least(env, min, keywords, required);
    else if (min == max)
        args->ensure_argc_is(env, min, keywords, required);
    else
        args->ensure_argc_between(env, min, max, keywords, required);
}

extern "C" uint64_t nat_llvm_args_array(Args *args, int keywords) {
    return nat_llvm_pack(args->to_array(keywords));
}

extern "C" Rust::Status nat_rust_project_block_args(Env *, size_t, size_t, ssize_t, ssize_t, bool, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_block_args_checked(Env *env, Args *args, int64_t min, int64_t max, int autosplat, int keywords, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = nat_rust_project_block_args(env, args->start_index(), args->size(keywords), min, max, autosplat != 0, env->method() != nullptr, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

static Rust::Status llvm_run_yield_checked(Env *env, Args &&args, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = env->nearest_block()->run_checked(env, std::move(args), nullptr, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_yield_checked(Env *env, uint64_t argc, const uint64_t *argv, int keywords, uint64_t *payload) {
    return with_args(argc, { Rust::ArgsSource::Kind::Tagged, argv }, keywords, [&](Args &&args, uint64_t *result) { return llvm_run_yield_checked(env, std::move(args), result); }, payload);
}

extern "C" uint64_t nat_llvm_global_get(Env *env, const char *name) {
    return nat_llvm_pack(env->global_get(SymbolObject::intern(name)));
}

extern "C" void nat_llvm_global_set(Env *env, const char *name, uint64_t value) {
    env->global_set(SymbolObject::intern(name), nat_llvm_unpack(value));
}

extern "C" uint64_t nat_llvm_array_shift(uint64_t array) {
    return nat_llvm_pack(nat_llvm_unpack(array).as_array()->shift());
}
extern "C" uint64_t nat_llvm_array_pop(uint64_t array) {
    return nat_llvm_pack(nat_llvm_unpack(array).as_array()->pop());
}

extern "C" uint64_t nat_llvm_hash(Env *env, uint64_t count, const uint64_t *items) {
    return nat_llvm_pack(HashObject::create_from_words(env, count, items));
}

extern "C" Rust::Status nat_rust_new_range(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

extern "C" uint64_t nat_llvm_range(Env *env, uint64_t begin, uint64_t end, int exclude) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_new_range(env, begin, end, exclude, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception);
}

static Rust::Status llvm_ivar(Env *env, uint64_t self, const char *name, uint64_t value, Rust::IvarOperation operation, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = Rust::nat_rust_access_compiled_ivar(env, self, SymbolObject::intern(name), value, operation, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_ivar_get_checked(Env *env, uint64_t self, const char *name, uint64_t *payload) {
    return llvm_ivar(env, self, name, NIL_VALUE, Rust::IvarOperation::Get, payload);
}

extern "C" Rust::Status nat_llvm_ivar_set_checked(Env *env, uint64_t self, const char *name, uint64_t value, uint64_t *payload) {
    return llvm_ivar(env, self, name, value, Rust::IvarOperation::Set, payload);
}

extern "C" void nat_llvm_const_set(Env *env, uint64_t ns, const char *name, uint64_t value, int strict) {
    if (strict)
        Object::const_set(env, nat_llvm_unpack(ns), SymbolObject::intern(name), nat_llvm_unpack(value));
    else
        Object::const_set_not_strict(env, SymbolObject::intern(name), nat_llvm_unpack(value));
}

extern "C" Rust::Status nat_rust_assign_compiled_constant(Env *, uint64_t, SymbolObject *, uint64_t, bool, LexicalScope *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_const_set_checked(Env *env, uint64_t ns, const char *name, uint64_t value, int strict, uint64_t *payload) {
    auto *global = GlobalEnv::the();
    std::exception_ptr native_exception;
    auto status = nat_rust_assign_compiled_constant(env, ns, SymbolObject::intern(name), value, strict, env->lexical_scope(), nat_llvm_pack(global->Object()), nat_llvm_pack(global->main_obj()), &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

static Rust::Status llvm_eval_type(Env *env, ModuleObject *type, LlvmCheckedFn fn, uint64_t *payload) {
    Env body_env;
    type->prepare_body_env(env, body_env);
    Args args;
    auto status = fn(&body_env, nat_llvm_pack(type), &args, nullptr, payload);
    if (status == Rust::Status::Ok)
        type->reset_body_defaults();
    return status;
}

extern "C" Rust::Status nat_llvm_declare_type_checked(Env *env, uint64_t ns, uint64_t self, const char *name, uint64_t superclass, LlvmCheckedFn fn, int is_private, int is_module, int explicit_superclass, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = Rust::capture_status([&] {
        auto mode = is_private ? Object::ConstLookupSearchMode::StrictPrivate : Object::ConstLookupSearchMode::Strict;
        auto symbol = SymbolObject::intern(name);
        auto status = Object::define_type_checked(env, nat_llvm_unpack(ns), nat_llvm_unpack(self), symbol, mode, nat_llvm_unpack(superclass), is_module, explicit_superclass, &native_exception, payload);
        if (status != Rust::Status::Ok)
            return status;
        return llvm_eval_type(env, nat_llvm_unpack(*payload).as_module(), fn, payload);
    },
        &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

// Older relocatable objects have no flag for an explicit superclass.
extern "C" Rust::Status nat_llvm_define_type_checked(Env *env, uint64_t ns, uint64_t self, const char *name, uint64_t superclass, LlvmCheckedFn fn, int is_private, int is_module, uint64_t *payload) {
    auto explicit_superclass = !is_module && nat_llvm_unpack(superclass) != GlobalEnv::the()->Object();
    return nat_llvm_declare_type_checked(env, ns, self, name, superclass, fn, is_private, is_module, explicit_superclass, payload);
}

extern "C" bool nat_rust_matches_file_return(Rust::Status, uint64_t, int64_t) noexcept;

extern "C" Rust::Status nat_rust_load_file(Env *, const char *, LlvmCheckedFn, bool, int64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_prepare_load(Env *env, const char *path, bool require_once, SymbolObject **filename, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        *filename = SymbolObject::intern(path);
        return nat_llvm_pack(bool_object(!require_once || GlobalEnv::the()->begin_require(env, *filename)));
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_execute_loaded_file(Env *env, const char *path, LlvmCheckedFn fn, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        Env loaded;
        loaded.set_caller(env);
        loaded.set_lexical_scope(GlobalEnv::the()->main_env()->lexical_scope());
        loaded.set_file(path);
        Args args;
        return fn(&loaded, nat_llvm_pack(GlobalEnv::the()->main_obj()), &args, nullptr, payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_cancel_loaded_file(Env *env, SymbolObject *filename, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        GlobalEnv::the()->cancel_require(env, filename);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_llvm_load_checked(Env *env, const char *path, LlvmCheckedFn fn, int require_once, int64_t return_point, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = nat_rust_load_file(env, path, fn, require_once, return_point, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" uint64_t nat_llvm_args_empty(Env *env, Args *args, int keywords) {
    return nat_llvm_pack(bool_object(args->size(keywords) == 0));
}

extern "C" uint64_t nat_llvm_args_shift(Env *env, Args *args, int keywords) {
    return nat_llvm_pack(args->shift(env, keywords));
}

extern "C" uint64_t nat_llvm_args_pop(Env *env, Args *args, int keywords) {
    return nat_llvm_pack(args->pop(env, keywords));
}

extern "C" uint64_t nat_llvm_lambda(Env *env, uint64_t proc, int64_t break_point) {
    auto block = to_block(env, nat_llvm_unpack(proc));
    block->set_type(Block::BlockType::Lambda);
    return nat_llvm_pack(proc_new(block, break_point));
}

extern "C" uint64_t nat_llvm_push_block(Env *env, Block *block, int nearest) {
    return nat_llvm_pack(proc_from_block_maybe(nearest ? env->nearest_block(true) : block));
}

extern "C" Rust::Status nat_llvm_send_dynamic_checked(Env *env, uint64_t self, uint64_t receiver, const char *name, uint64_t array, Args *forwarded, int public_only, int keywords, const char *file, uint64_t line, uint64_t block, int setter, uint64_t *payload) {
    env->set_file(file);
    env->set_line(line);
    auto dispatch = [&](Args &&args, uint64_t *result) {
        return checked_send([&](auto *exit) { return llvm_send(env, self, receiver, name, std::move(args), public_only, block, setter, exit); }, result);
    };
    if (forwarded)
        return with_args(forwarded->size(), { Rust::ArgsSource::Kind::Stack, nullptr, forwarded->start_index() }, forwarded->has_keyword_hash(), dispatch, payload);
    return with_array_args(array, keywords, dispatch, payload);
}

extern "C" Rust::Status nat_rust_append_splat(Env *, uint64_t, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_destructure_array(Env *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_case_equal(Env *, uint64_t, uint64_t, bool, std::exception_ptr *, uint64_t *) noexcept;

template <typename Operation>
static Rust::Status checked_array_operation(Operation operation) {
    std::exception_ptr native_exception;
    auto status = operation(&native_exception);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_array_concat_checked(Env *env, uint64_t array, uint64_t other, uint64_t *payload) {
    return checked_array_operation([&](auto *native_exception) { return nat_rust_append_splat(env, array, other, native_exception, payload); });
}

extern "C" void nat_llvm_array_push(uint64_t array, uint64_t value) {
    nat_llvm_unpack(array).as_array()->push(nat_llvm_unpack(value));
}

extern "C" Rust::Status nat_llvm_to_array_checked(Env *env, uint64_t value, uint64_t *payload) {
    return checked_array_operation([&](auto *native_exception) { return nat_rust_destructure_array(env, value, native_exception, payload); });
}

extern "C" Rust::Status nat_llvm_yield_array_checked(Env *env, uint64_t array, int keywords, uint64_t *payload) {
    return with_array_args(array, keywords, [&](Args &&args, uint64_t *result) { return llvm_run_yield_checked(env, std::move(args), result); }, payload);
}

extern "C" Rust::Status nat_rust_cached_regexp(Env *, const char *, uint64_t, int, int, Rust::OnceCache **, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_create_literal_regexp(Env *env, const char *bytes, uint64_t size, int options, int encoding_flag, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto encoding = encoding_flag == 1 ? EncodingObject::get(Encoding::EUC_JP) : nullptr;
        auto source_encoding = EncodingObject::get(encoding_flag == 2 ? Encoding::ASCII_8BIT : Encoding::UTF_8);
        auto pattern = StringObject::create(String(bytes, size), source_encoding);
        auto regex = regexp_new(env, pattern, options, encoding);
        regex->freeze();
        return nat_llvm_pack(regex);
    },
        native_exception, payload);
}

extern "C" uint64_t nat_llvm_regexp(Env *env, const char *bytes, uint64_t size, int options, int encoding_flag, Rust::OnceCache **cache) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_cached_regexp(env, bytes, size, options, encoding_flag, cache, &native_exception, &payload);
    return Rust::unwrap(status, payload, native_exception);
}

extern "C" uint64_t nat_llvm_string_regexp(Env *env, uint64_t source, int options, int encoding_flag) {
    auto *pattern = nat_llvm_unpack(source).as_string();
    EncodingObject *encoding = nullptr;
    if (pattern->is_ascii_only()) {
        if (encoding_flag == 1)
            encoding = EncodingObject::get(Encoding::EUC_JP);
        else if (encoding_flag == 2)
            encoding = EncodingObject::get(Encoding::UTF_8);
    }
    auto regex = regexp_new(env, pattern, options, encoding);
    regex->freeze();
    return nat_llvm_pack(regex);
}

extern "C" Rust::Status nat_rust_interpolate_string(Env *, StringObject *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" void nat_llvm_string_append(Env *env, uint64_t string, uint64_t part) {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_interpolate_string(env, nat_llvm_unpack(string).as_string(), part, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_llvm_case_equal_checked(Env *env, uint64_t value, uint64_t pattern, int splat, uint64_t *payload) {
    return checked_array_operation([&](auto *native_exception) { return nat_rust_case_equal(env, value, pattern, splat != 0, native_exception, payload); });
}

// Exception regions keep C++ exception handling in the bridge. LLVM callbacks
// share their caller's Env, so locals and closures retain their Ruby scope.
using LlvmCheckedRegionFn = Rust::Status (*)(Env *, uint64_t, Args *, Block *, uint64_t *, ExceptionObject *, uint64_t *);

extern "C" Rust::Status nat_rust_call_region(Env *env, uint64_t self, Args *args, Block *block, LlvmCheckedRegionFn callback, uint64_t *frame, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        return callback(env, self, args, block, frame, reinterpret_cast<ExceptionObject *>(exception), payload);
    },
        native_exception, payload);
}

extern "C" void nat_rust_set_rescued(bool rescued) noexcept {
    GlobalEnv::the()->set_rescued(rescued);
}

extern "C" Rust::Status nat_rust_rescue_region(Env *, uint64_t, Args *, Block *, LlvmCheckedRegionFn, LlvmCheckedRegionFn, uint64_t *, int64_t, std::exception_ptr *, uint64_t *) noexcept;
extern "C" Rust::Status nat_rust_ensure_region(Env *, uint64_t, Args *, Block *, LlvmCheckedRegionFn, LlvmCheckedRegionFn, uint64_t *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_rescue_checked(Env *env, uint64_t self, Args *args, Block *block, LlvmCheckedRegionFn body, LlvmCheckedRegionFn handler, uint64_t *frame, int64_t retry_point, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = nat_rust_rescue_region(env, self, args, block, body, handler, frame, retry_point, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_ensure_checked(Env *env, uint64_t self, Args *args, Block *block, LlvmCheckedRegionFn body, LlvmCheckedRegionFn handler, uint64_t *frame, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = nat_rust_ensure_region(env, self, args, block, body, handler, frame, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_rust_once_region(Env *, uint64_t, Args *, Block *, Rust::OnceCache **, LlvmCheckedRegionFn, uint64_t *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_once_checked(Env *env, uint64_t self, Args *args, Block *block, Rust::OnceCache **cache, LlvmCheckedRegionFn body, uint64_t *frame, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = nat_rust_once_region(env, self, args, block, cache, body, frame, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_jump_checked(Env *env, uint64_t value, int is_return, int64_t point, uint64_t *payload) {
    return Rust::capture_ruby_exit([&] {
        auto exception = env->prepare_local_jump_error(nat_llvm_unpack(value), is_return ? LocalJumpErrorType::Return : LocalJumpErrorType::Break, point);
        *payload = reinterpret_cast<uintptr_t>(exception);
        return Rust::Status::RubyException;
    },
        payload);
}

extern "C" Rust::Status nat_llvm_retry_checked(Env *env, int64_t point, uint64_t *payload) {
    return nat_llvm_jump_checked(env, NIL_VALUE, 1, point, payload);
}

extern "C" uint64_t nat_llvm_match_break(Env *env, ExceptionObject *exception, int64_t point) {
    if (exception->is_local_jump_error_with_break_point(point))
        return nat_llvm_pack(exception->ivar_get(env, "@exit_value"_s));
    env->raise_exception(exception);
}

extern "C" Rust::Status nat_rust_rescue_pattern_is_local_jump(uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto pattern = nat_llvm_unpack(bits);
        if (!pattern.is_class())
            return false;
        auto name = pattern.as_class()->name();
        return name && name.value() == "LocalJumpError";
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_rescue_case_equal(Env *env, uint64_t pattern, ExceptionObject *exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        return checked_send([&](auto *exit) {
            auto result = nat_llvm_unpack(pattern).send(env, "==="_s, Args { Value { exception } }, nullptr, exit);
            return nat_llvm_pack(result);
        },
            payload);
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_match_exception(Env *, ExceptionObject *, uint64_t, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_llvm_match_exception_checked(Env *env, ExceptionObject *exception, uint64_t patterns, uint64_t *payload) {
    // A case-equality callback can collect while Rust reads the pattern array.
    ArrayObject *volatile pattern_owner = nat_llvm_unpack(patterns).as_array();
    ExceptionObject *volatile exception_owner = exception;
    std::exception_ptr native_exception;
    auto status = nat_rust_match_exception(env, exception, patterns, &native_exception, payload);
    static_cast<void>(pattern_owner);
    static_cast<void>(exception_owner);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" uint64_t nat_llvm_rescued() {
    return nat_llvm_pack(bool_object(GlobalEnv::the()->rescued()));
}

extern "C" uint64_t nat_llvm_singleton_class(Env *env, uint64_t object) {
    return nat_llvm_pack(Object::singleton_class(env, nat_llvm_unpack(object)));
}

extern "C" Rust::Status nat_llvm_singleton_class_checked(Env *env, uint64_t object, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = Object::singleton_class_checked(env, nat_llvm_unpack(object), &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_with_singleton_checked(Env *env, uint64_t object, LlvmCheckedFn fn, uint64_t *payload) {
    auto status = nat_llvm_singleton_class_checked(env, object, payload);
    if (status != Rust::Status::Ok)
        return status;
    auto *singleton = nat_llvm_unpack(*payload).as_class();
    return Rust::capture_ruby_exit([&] { return llvm_eval_type(env, singleton, fn, payload); }, payload);
}

extern "C" void nat_llvm_module_eval_string_scope(Env *env, uint64_t receiver) {
    auto self = nat_llvm_unpack(receiver);
    if (self.is_module())
        env->set_lexical_scope(new LexicalScope { env->lexical_scope(), self.as_module() });
}

extern "C" void nat_llvm_alias(Env *env, uint64_t self, uint64_t new_name, uint64_t old_name) {
    Object::method_alias(env, nat_llvm_unpack(self), nat_llvm_unpack(new_name), nat_llvm_unpack(old_name));
}

extern "C" Rust::Status nat_llvm_alias_checked(Env *env, uint64_t self, uint64_t new_name, uint64_t old_name, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = Object::method_alias_checked(env, nat_llvm_unpack(self), nat_llvm_unpack(new_name), nat_llvm_unpack(old_name), &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_super_checked(Env *env, uint64_t receiver, uint64_t array, Args *forwarded, uint64_t block, Block *default_block, int with_block, int keywords, uint64_t *payload) {
    auto dispatch = [&](Args &&args, uint64_t *result) {
        return checked_send([&](auto *exit) {
            auto passed_block = with_block ? to_block(env, nat_llvm_unpack(block)) : default_block;
            return nat_llvm_pack(super(env, nat_llvm_unpack(receiver), std::move(args), passed_block, exit));
        },
            result);
    };
    if (forwarded)
        return with_args(forwarded->original_size(), { Rust::ArgsSource::Kind::Stack, nullptr, forwarded->original_start_index() }, forwarded->has_keyword_hash(), dispatch, payload);
    return with_array_args(array, keywords, dispatch, payload);
}

static Vector<SymbolObject *> llvm_keyword_names(uint64_t count, const uint64_t *names) {
    Vector<SymbolObject *> result;
    for (uint64_t i = 0; i < count; ++i)
        result.push(nat_llvm_unpack(names[i]).as_symbol());
    return result;
}

extern "C" void nat_llvm_check_keywords(Env *env, Args *args, uint64_t required_count, const uint64_t *required, uint64_t optional_count, const uint64_t *optional, int rest) {
    args->check_keyword_args(env, llvm_keyword_names(required_count, required), llvm_keyword_names(optional_count, optional), static_cast<Args::KeywordRestType>(rest));
}

extern "C" uint64_t nat_llvm_keyword_get(Env *env, Args *args, const char *name) {
    return nat_llvm_pack(args->keyword_arg(env, SymbolObject::intern(name)));
}

extern "C" uint64_t nat_llvm_keyword_present(Env *env, Args *args, const char *name) {
    return nat_llvm_pack(bool_object(args->keyword_arg_present(env, SymbolObject::intern(name))));
}

extern "C" uint64_t nat_llvm_keyword_rest(Env *env, Args *args, uint64_t count, const uint64_t *without) {
    return nat_llvm_pack(args->keyword_arg_rest(env, llvm_keyword_names(count, without)));
}

extern "C" uint64_t nat_llvm_pop_keywords(Args *args) {
    return nat_llvm_pack(args->has_keyword_hash() ? args->pop_keyword_hash() : HashObject::create());
}

extern "C" Rust::Status nat_llvm_hash_merge_checked(Env *env, uint64_t hash, uint64_t other, uint64_t *payload) {
    auto value = nat_llvm_unpack(other);
    if (value.is_nil()) {
        *payload = hash;
        return Rust::Status::Ok;
    }

    std::exception_ptr native_exception;
    Args args { value };
    auto status = nat_rust_hash_merge(env, nullptr, nat_llvm_unpack(hash).as_hash(), true, &args, args.size(), &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

// Keep these values in sync with the Rust classifier and LLVM switch.
enum class LoopBranch : uint64_t {
    Continue = 0,
    Break = 1,
    Next = 2,
    Redo = 3,
};

extern "C" LoopBranch nat_rust_loop_branch(uint64_t, int64_t, int64_t, int64_t) noexcept;

extern "C" Rust::Status nat_llvm_loop_step_checked(Env *env, uint64_t self, Args *args, Block *block, LlvmCheckedRegionFn fn, uint64_t *frame, ExceptionObject *exception, LoopBranch *branch, int64_t break_point, int64_t next_point, int64_t redo_point, uint64_t *payload) {
    *branch = LoopBranch::Continue;
    auto status = Rust::capture_ruby_exit([&] {
        ThreadObject::deliver_current_pending(env, ThreadObject::CheckpointKind::NonBlocking);
        return fn(env, self, args, block, frame, exception, payload);
    },
        payload);
    if (status != Rust::Status::RubyException)
        return status;

    *branch = nat_rust_loop_branch(*payload, break_point, next_point, redo_point);
    if (*branch == LoopBranch::Continue)
        return status;
    if (*branch == LoopBranch::Break)
        *payload = nat_llvm_pack(reinterpret_cast<ExceptionObject *>(*payload)->ivar_get(env, "@exit_value"_s));
    return Rust::Status::Ok;
}

extern "C" void nat_llvm_redo() {
    FiberObject::current()->set_redo_flag();
}

using LlvmEntryFn = Rust::Status (*)(Env *, uint64_t, uint64_t *);

using LlvmProgramEntry = uint64_t (*)(Env *, uint64_t);

// Runs a shared library's or object's top-level code in a frame of its own
// under the loader's environment.
extern "C" uint64_t nat_llvm_run_library_initializer(Env *env, uint64_t self, LlvmProgramEntry entry) {
    Env file_env { *env };
    file_env.set_caller(env->caller());
    return entry(&file_env, self);
}

// Calls a library's `nat_init_<name>`, returning a Ruby exception it raises
// as a status instead of unwinding into the caller.
extern "C" Rust::Status nat_llvm_call_library_initializer(LlvmProgramEntry initializer, Env *env, uint64_t self, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return initializer(env, self); }, native_exception, payload);
}

// Runs one REPL input: 0 with its value written to `result_memory`, or 1
// after reporting an uncaught exception.
extern "C" int nat_llvm_repl_eval(Env *env, Value *result_memory, LlvmProgramEntry entry) {
    auto self = GlobalEnv::the()->main_obj();
    volatile bool run_exit_handlers = true;
    Value result = Value::nil();
    try {
        result = nat_llvm_unpack(entry(env, nat_llvm_pack(self)));
        run_exit_handlers = false;
        run_at_exit_handlers(env);
    } catch (ExceptionObject *exception) {
        handle_top_level_exception(env, exception, run_exit_handlers);
        return 1;
    }
    memcpy(result_memory, &result, sizeof(Value));
    return 0;
}

extern "C" uint64_t nat_llvm_run_entry(Env *env, uint64_t self, LlvmEntryFn fn, int64_t point) {
    uint64_t payload = NIL_VALUE;
    auto status = Rust::capture_ruby_exit([&] { return fn(env, self, &payload); }, &payload);
    if (status != Rust::Status::Ok && nat_rust_matches_file_return(status, payload, point))
        return nat_llvm_pack(reinterpret_cast<ExceptionObject *>(payload)->ivar_get(env, "@exit_value"_s));
    return Rust::unwrap(status, payload, {});
}

extern "C" uint64_t nat_llvm_cvar_get(Env *env, uint64_t self_bits, const char *name, int nil_default) {
    auto self = nat_llvm_unpack(self_bits);
    auto symbol = SymbolObject::intern(name);
    return nat_llvm_pack(nil_default ? self->cvar_get_maybe(env, symbol).value_or(Value::nil()) : self->cvar_get(env, symbol));
}

extern "C" void nat_llvm_cvar_set(Env *env, uint64_t self, const char *name, uint64_t value) {
    nat_llvm_unpack(self)->cvar_set(env, SymbolObject::intern(name), nat_llvm_unpack(value));
}

// Keep these tags in sync with LexicalClassVariableOperation in module_object.rs.
enum class LexicalClassVariableOperation : uint32_t {
    Read,
    ReadOrNil,
    Write,
};

using RustCallable = Rust::Status (*)(Env *, uint64_t, const uint64_t *, size_t, std::exception_ptr *, uint64_t *) noexcept;

// Calls the Rust function named by a `__rust_call__` macro. Compiled code
// has no slot for a C++ exception, so one is rethrown here.
extern "C" Rust::Status nat_llvm_rust_call_checked(Env *env, uint64_t self, RustCallable function, const uint64_t *args, size_t argc, uint64_t *payload) {
    std::exception_ptr native_exception;
    auto status = function(env, self, args, argc, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_rust_lexical_cvar(Env *, LexicalScope *, SymbolObject *, uint64_t, LexicalClassVariableOperation, std::exception_ptr *, uint64_t *) noexcept;

static Rust::Status lexical_cvar(Env *env, const char *name, uint64_t value, LexicalClassVariableOperation operation, uint64_t *payload) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    std::exception_ptr native_exception;
    auto status = nat_rust_lexical_cvar(env, env->lexical_scope(), SymbolObject::intern(name), value, operation, &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_llvm_cvar_get_checked(Env *env, const char *name, int nil_default, uint64_t *payload) {
    return lexical_cvar(env, name, NIL_VALUE, nil_default ? LexicalClassVariableOperation::ReadOrNil : LexicalClassVariableOperation::Read, payload);
}

extern "C" Rust::Status nat_llvm_cvar_set_checked(Env *env, const char *name, uint64_t value, uint64_t *payload) {
    return lexical_cvar(env, name, value, LexicalClassVariableOperation::Write, payload);
}

extern "C" uint64_t nat_llvm_alias_global(Env *env, uint64_t new_name, uint64_t old_name) {
    return nat_llvm_pack(env->global_alias(nat_llvm_unpack(new_name).to_symbol(env, Value::Conversion::Strict), nat_llvm_unpack(old_name).to_symbol(env, Value::Conversion::Strict)));
}

extern "C" uint64_t nat_llvm_undef_method(Env *env, uint64_t self, uint64_t name) {
    return nat_llvm_pack(Object::undefine_method(env, nat_llvm_unpack(self), nat_llvm_unpack(name).to_symbol(env, Value::Conversion::Strict)));
}

extern "C" Rust::Status nat_llvm_undef_method_checked(Env *env, uint64_t self, uint64_t name, uint64_t *payload) {
    auto receiver = nat_llvm_unpack(self);
    auto *owner = receiver.is_module() ? receiver.as_module() : receiver.klass();
    std::exception_ptr native_exception;
    auto status = owner->undefine_method_checked(env, nat_llvm_unpack(name), &native_exception, payload);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    return status;
}

extern "C" Rust::Status nat_rust_probe_defined(Env *, uint64_t, Args *, Block *, LlvmCheckedRegionFn, uint64_t *, std::exception_ptr *, uint64_t *, bool *) noexcept;

extern "C" Rust::Status nat_llvm_is_defined_checked(Env *env, uint64_t self, Args *args, Block *block, LlvmCheckedRegionFn fn, uint64_t *frame, const char *type, uint64_t *payload) {
    std::exception_ptr native_exception;
    bool defined;
    auto status = nat_rust_probe_defined(env, self, args, block, fn, frame, &native_exception, payload, &defined);
    if (status == Rust::Status::NativeException)
        std::rethrow_exception(native_exception);
    if (status != Rust::Status::Ok)
        return status;
    *payload = NIL_VALUE;
    if (defined) {
        auto result = StringObject::create(type);
        result->freeze();
        *payload = nat_llvm_pack(result);
    }
    return Rust::Status::Ok;
}

extern "C" void nat_llvm_method_defined(Env *env, uint64_t receiver, const char *name, int include_all) {
    if (!nat_llvm_unpack(receiver).respond_to(env, SymbolObject::intern(name), include_all))
        throw ExceptionObject::create();
}

extern "C" Rust::Status nat_llvm_ivar_defined_checked(Env *env, uint64_t self, const char *name, uint64_t *payload) {
    auto status = llvm_ivar(env, self, name, NIL_VALUE, Rust::IvarOperation::Defined, payload);
    if (status != Rust::Status::Ok)
        return status;
    if (nat_llvm_unpack(*payload).is_true()) {
        *payload = NIL_VALUE;
        return Rust::Status::Ok;
    }
    *payload = reinterpret_cast<uintptr_t>(ExceptionObject::create());
    return Rust::Status::RubyException;
}

extern "C" void nat_llvm_global_defined(Env *env, const char *name) {
    if (!env->global_defined(SymbolObject::intern(name)))
        throw ExceptionObject::create();
}

extern "C" uint64_t nat_llvm_last_match(Env *env) {
    return nat_llvm_pack(env->last_match());
}

extern "C" uint64_t nat_llvm_array_empty(uint64_t array) {
    return nat_llvm_pack(bool_object(nat_llvm_unpack(array).as_array()->is_empty()));
}

extern "C" void nat_llvm_hash_put(Env *env, uint64_t hash, uint64_t key, uint64_t value) {
    nat_llvm_unpack(hash).as_hash()->put(env, nat_llvm_unpack(key), nat_llvm_unpack(value));
}

extern "C" uint64_t nat_llvm_hash_delete(Env *env, uint64_t hash, const char *name) {
    return nat_llvm_pack(nat_llvm_unpack(hash).as_hash()->remove(env, SymbolObject::intern(name)).value());
}

extern "C" uint64_t nat_llvm_hash_has_key(Env *env, uint64_t hash, const char *name) {
    return nat_llvm_pack(bool_object(nat_llvm_unpack(hash).as_hash()->has_key(env, SymbolObject::intern(name))));
}

extern "C" uint64_t nat_llvm_dup_object(Env *env, uint64_t object) {
    return nat_llvm_pack(nat_llvm_unpack(object)->duplicate(env));
}

extern "C" void nat_llvm_check_defined(uint64_t value) {
    if (nat_llvm_unpack(value).is_nil())
        throw ExceptionObject::create();
}
