#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_iclass(void *, ModuleObject *, ModuleObject *) noexcept;
extern "C" ModuleObject *nat_rust_iclass_wrapped(const void *) noexcept;
extern "C" Rust::Status nat_rust_trace_iclass(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

IClassObject *IClassObject::create(ModuleObject *wrapped, ClassObject *super, ModuleObject *includer) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    // IClasses can be allocated during early bootstrap, before Class exists.
    auto *klass = GlobalEnv::the() ? GlobalEnv::the()->Class() : nullptr;
    auto *iclass = static_cast<IClassObject *>(allocate_class(klass, allocation_size + 2 * sizeof(void *)));
    iclass->mark_iclass_node();
    nat_rust_init_iclass(iclass->iclass_data(), wrapped, includer);
    iclass->set_superclass_DANGEROUSLY(super);
    return iclass;
}

ModuleObject *IClassObject::wrapped_module() const {
    return nat_rust_iclass_wrapped(iclass_data());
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
    auto status = nat_rust_trace_iclass(iclass_data(), &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

TM::String IClassObject::dbg_inspect(int) const {
    auto *wrapped = wrapped_module();
    auto wrapped_name = wrapped ? wrapped->name().value_or("none") : "<null>";
    return TM::String::format("<IClassObject {h} wrapping=\"{}\">", this, wrapped_name);
}

}
