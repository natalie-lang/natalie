#include "natalie.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" void nat_rust_init_iclass(void *, ModuleObject *, ModuleObject *) noexcept;
extern "C" ModuleObject *nat_rust_iclass_wrapped(const void *) noexcept;

ModuleObject *IClassObject::wrapped_module() const {
    return nat_rust_iclass_wrapped(iclass_data());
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

TM::String IClassObject::dbg_inspect(int) const {
    auto *wrapped = wrapped_module();
    auto wrapped_name = wrapped ? wrapped->name().value_or("none") : "<null>";
    return TM::String::format("<IClassObject {h} wrapping=\"{}\">", this, wrapped_name);
}

}
