#pragma once

#include "natalie/class_object.hpp"
#include "natalie/forward.hpp"

namespace Natalie {

extern "C" const void *nat_rust_iclass_data(const IClassObject *) noexcept;

// IClassObject is a thin proxy node spliced into a class's superclass chain
// when a module is `include`d, `prepend`ed, or `extend`ed. It shares the
// wrapped module's method, constant, and class-variable tables so that later
// `def`s on the module are visible to every including class. IClasses are an
// internal implementation detail and must never leak to user-visible code:
// `defined_class()` always reports the wrapped module instead.
class IClassObject : public ClassObject {
public:
    static IClassObject *create(ModuleObject *wrapped, ClassObject *super, ModuleObject *includer);

    bool is_iclass() const override { return true; }

    ModuleObject *wrapped_module() const;
    ModuleObject *defined_class() override { return wrapped_module(); }

    // The origin iclass for prepend wraps a real class (the class whose own
    // methods got displaced by the prepend). All other iclasses wrap a Module.
    bool is_origin_iclass() const {
        auto *wrapped = wrapped_module();
        return wrapped && wrapped->type() == Object::Type::Class;
    }

    const Rust::MethodTable *methods_table() const override;
    Rust::Constants *&constants_table() override;
    const Rust::Constants *constants_table() const override;
    Rust::ClassVariables *&class_vars_table() override;
    const Rust::ClassVariables *class_vars_table() const override;

    void visit_children(Visitor &) const override;

    TM::String dbg_inspect(int indent = 0) const override;

    IClassObject(const IClassObject &) = delete;
    IClassObject &operator=(const IClassObject &) = delete;

private:
    IClassObject(ModuleObject *wrapped, ClassObject *super, ModuleObject *includer);

    friend const void *nat_rust_iclass_data(const IClassObject *) noexcept;
    // Capacity and alignment are checked by IClassData in Rust.
    alignas(void *) std::byte m_data[2 * sizeof(void *)];
};

}
