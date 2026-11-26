#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_iclass(void *, ModuleObject *, ModuleObject *) noexcept;
extern "C" ModuleObject *nat_rust_iclass_wrapped(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_iclass(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

IClassObject::IClassObject(ModuleObject *wrapped, ClassObject *super, ModuleObject *includer)
    : ClassObject { reinterpret_cast<ClassObject *>(-1) } {
    // We avoid going through GlobalEnv::the()->Class() because iclasses can be
    // allocated during early bootstrap before Class is wired up. The bogus -1
    // klass marker is replaced below if Class is available.
    set_klass(GlobalEnv::the() ? GlobalEnv::the()->Class() : nullptr);
    mark_iclass_node();
    nat_rust_init_iclass(m_data, wrapped, includer);
    set_superclass_DANGEROUSLY(super);
}

IClassObject *IClassObject::create(ModuleObject *wrapped, ClassObject *super, ModuleObject *includer) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return new IClassObject(wrapped, super, includer);
}

extern "C" const void *nat_rust_iclass_data(const IClassObject *proxy) noexcept {
    return proxy->m_data;
}

ModuleObject *IClassObject::wrapped_module() const {
    return nat_rust_iclass_wrapped(m_data);
}

const Rust::MethodTable *IClassObject::methods_table() const {
    return wrapped_module()->methods_table();
}

Rust::Constants *&IClassObject::constants_table() {
    return wrapped_module()->constants_table();
}

const Rust::Constants *IClassObject::constants_table() const {
    return static_cast<const ModuleObject *>(wrapped_module())->constants_table();
}

Rust::ClassVariables *&IClassObject::class_vars_table() {
    return wrapped_module()->class_vars_table();
}

const Rust::ClassVariables *IClassObject::class_vars_table() const {
    return static_cast<const ModuleObject *>(wrapped_module())->class_vars_table();
}

void IClassObject::visit_children(Visitor &visitor) const {
    ClassObject::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_iclass(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

TM::String IClassObject::dbg_inspect(int) const {
    auto *wrapped = wrapped_module();
    auto wrapped_name = wrapped ? wrapped->name().value_or("none") : "<null>";
    return TM::String::format("<IClassObject {h} wrapping=\"{}\">", this, wrapped_name);
}

}
