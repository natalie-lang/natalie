#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

struct AutoloadContext {
    Constant *constant;
    ModuleObject *owner;
    Env *env;
    Value self;
    Block *block;
    MethodFnPtr fn;
};

extern "C" Rust::Status nat_rust_autoload(AutoloadContext *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_remove_autoload(AutoloadContext *load, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        load->owner->remove_const(load->constant->name());
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_run_autoload(AutoloadContext *load, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        if (load->block)
            load->block->run(load->env);
        else {
            assert(load->fn);
            load->fn(load->env, load->self, {}, nullptr);
        }
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_restore_autoload(AutoloadContext *load, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
        auto name = load->constant->name();
        // Roll back a provisional value and preserve any new registration.
        auto replacement = load->owner->get_constant(name, nullptr);
        if (!replacement || replacement->value())
            load->owner->constants_table().put(name, load->constant);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

void Constant::autoload(Env *env, Value self, ModuleObject *owner) {
    AutoloadContext load { this, owner, env, self, m_autoload_block, m_autoload_fn };
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_autoload(&load, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

void Constant::visit_children(Visitor &visitor) const {
    visitor.visit(m_name);
    if (m_value)
        visitor.visit(m_value.value());
    visitor.visit(m_autoload_path);
    visitor.visit(m_autoload_block);
}

TM::String Constant::dbg_inspect(int) const {
    return TM::String::format("<Constant {h} name={}>", this, m_name ? m_name->string() : "null");
}

}
