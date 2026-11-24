#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_constant(void *, Cell *, uint64_t) noexcept;
extern "C" void nat_rust_init_autoload(void *, Cell *, Cell *, Cell *) noexcept;
extern "C" void nat_rust_drop_constant(void *) noexcept;
extern "C" Cell *nat_rust_constant_name(const void *) noexcept;
extern "C" bool nat_rust_constant_value(const void *, uint64_t *) noexcept;
extern "C" bool nat_rust_constant_is_private(const void *) noexcept;
extern "C" void nat_rust_constant_set_private(void *, bool) noexcept;
extern "C" bool nat_rust_constant_is_deprecated(const void *) noexcept;
extern "C" void nat_rust_constant_set_deprecated(void *, bool) noexcept;
extern "C" bool nat_rust_constant_needs_load(const void *, bool) noexcept;
extern "C" Cell *nat_rust_constant_path(const void *) noexcept;
extern "C" Cell *nat_rust_constant_block(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_constant(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

Constant::Constant(SymbolObject *name, Value value) {
    nat_rust_init_constant(m_data, name, nat_llvm_pack(value));
}

Constant::Constant(SymbolObject *name, MethodFnPtr fn, StringObject *path)
    : m_autoload_fn { fn } {
    nat_rust_init_autoload(m_data, name, nullptr, path);
}

Constant::Constant(SymbolObject *name, Block *block, StringObject *path) {
    nat_rust_init_autoload(m_data, name, block, path);
}

Constant::~Constant() {
    nat_rust_drop_constant(m_data);
}

SymbolObject *Constant::name() const {
    return static_cast<SymbolObject *>(nat_rust_constant_name(m_data));
}

Optional<Value> Constant::value() const {
    uint64_t bits = NIL_VALUE;
    if (!nat_rust_constant_value(m_data, &bits))
        return {};
    return nat_llvm_unpack(bits);
}

bool Constant::is_private() const {
    return nat_rust_constant_is_private(m_data);
}

void Constant::set_private(bool is_private) {
    nat_rust_constant_set_private(m_data, is_private);
}

bool Constant::is_deprecated() const {
    return nat_rust_constant_is_deprecated(m_data);
}

void Constant::set_deprecated(bool is_deprecated) {
    nat_rust_constant_set_deprecated(m_data, is_deprecated);
}

bool Constant::needs_load() const {
    return nat_rust_constant_needs_load(m_data, m_autoload_fn != nullptr);
}

StringObject *Constant::autoload_path() const {
    return static_cast<StringObject *>(nat_rust_constant_path(m_data));
}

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
    auto block = static_cast<Block *>(nat_rust_constant_block(m_data));
    AutoloadContext load { this, owner, env, self, block, m_autoload_fn };
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_autoload(&load, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

extern "C" Rust::Status nat_rust_visit_constant_cell(Cell::Visitor *visitor, const Cell *child, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        visitor->visit(child);
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

extern "C" Rust::Status nat_rust_visit_constant_value(Cell::Visitor *visitor, uint64_t bits, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&] {
        visitor->visit(nat_llvm_unpack(bits));
        return Rust::Status::Ok;
    },
        native_exception, payload);
}

void Constant::visit_children(Visitor &visitor) const {
    std::exception_ptr native_exception;
    uint64_t payload = NIL_VALUE;
    auto status = nat_rust_trace_constant(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

TM::String Constant::dbg_inspect(int) const {
    auto symbol = name();
    return TM::String::format("<Constant {h} name={}>", this, symbol ? symbol->string() : "null");
}

}
