#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

using Rust::ReadGlobalHook;
using Rust::Status;
using Rust::WriteGlobalHook;

extern "C" void nat_rust_init_global_data(void *, SymbolObject *, uint64_t, bool, bool) noexcept;
extern "C" bool nat_rust_global_is_readonly(const void *) noexcept;
extern "C" bool nat_rust_global_stored_value(const void *, uint64_t *) noexcept;
extern "C" void nat_rust_install_global_read_hook(void *, ReadGlobalHook) noexcept;
extern "C" void nat_rust_install_global_write_hook(void *, WriteGlobalHook) noexcept;
extern "C" Status nat_rust_visit_global_data(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" void *nat_rust_global_data(GlobalVariableInfo *info) noexcept {
    return info->m_data;
}

extern "C" Status nat_rust_global_match_part(Env *env, uint64_t matched, ReadGlobalHook part, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        auto *match = nat_llvm_unpack(matched).as_match_data();
        switch (part) {
        case ReadGlobalHook::PreMatch:
            return nat_llvm_pack(match->pre_match(env));
        case ReadGlobalHook::PostMatch:
            return nat_llvm_pack(match->post_match(env));
        case ReadGlobalHook::WholeMatch:
            return nat_llvm_pack(match->to_s(env));
        default:
            abort();
        }
    },
        native_exception, payload);
}

extern "C" int nat_rust_global_match_count(uint64_t matched) noexcept {
    return static_cast<int>(nat_llvm_unpack(matched).as_match_data()->size());
}

extern "C" Status nat_rust_global_match_group(uint64_t matched, int group, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(matched).as_match_data()->group(group));
    },
        native_exception, payload);
}

extern "C" bool nat_rust_global_is_match_data(uint64_t value) noexcept {
    return nat_llvm_unpack(value).is_match_data();
}

extern "C" void nat_rust_global_set_verbose(bool verbose) noexcept {
    GlobalEnv::the()->set_verbose(verbose);
}

extern "C" Status nat_rust_global_warn_deprecated(Env *env, SymbolObject *name, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        env->deprecation_warn("'{}' is deprecated", name->string());
        return Status::Ok;
    },
        native_exception, payload);
}

extern "C" Status nat_rust_global_to_integer(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(nat_llvm_unpack(value).to_int(env));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_global_responds_to_write(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] {
        return nat_llvm_pack(bool_object(nat_llvm_unpack(value).respond_to(env, "write"_s)));
    },
        native_exception, payload);
}

extern "C" Status nat_rust_global_write_error(Env *env, SymbolObject *name, WriteGlobalHook hook, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Status {
        switch (hook) {
        case WriteGlobalHook::StringOrNil:
        case WriteGlobalHook::DeprecatedString:
            env->raise("TypeError", "value of {} must be String", name->string());
        case WriteGlobalHook::LastMatch:
            env->raise("TypeError", "wrong argument type {} (expected MatchData)", nat_llvm_unpack(value).klass()->inspect_module());
        case WriteGlobalHook::Stdout:
            env->raise("TypeError", "$stdout must have write method, {} given", nat_llvm_unpack(value).klass()->inspect_module());
        case WriteGlobalHook::ExceptionBacktrace:
            env->raise("ArgumentError", "$! not set");
        default:
            abort();
        }
    },
        native_exception, payload);
}

GlobalVariableInfo::GlobalVariableInfo(SymbolObject *name, Optional<Value> value, bool readonly) {
    nat_rust_init_global_data(m_data, name, nat_llvm_pack(value.value_or(Value::nil())), value.has_value(), readonly);
}

bool GlobalVariableInfo::is_readonly() const {
    return nat_rust_global_is_readonly(m_data);
}

void GlobalVariableInfo::set_read_hook(ReadGlobalHook hook) {
    nat_rust_install_global_read_hook(m_data, hook);
}

void GlobalVariableInfo::set_write_hook(WriteGlobalHook hook) {
    nat_rust_install_global_write_hook(m_data, hook);
}

void GlobalVariableInfo::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_visit_global_data(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

String GlobalVariableInfo::dbg_inspect(int) const {
    uint64_t value = 0;
    auto present = nat_rust_global_stored_value(m_data, &value);
    return String::format("<GlobalVariableInfo {h} value={}>", this, present ? nat_llvm_unpack(value).dbg_inspect() : "none");
}

}
