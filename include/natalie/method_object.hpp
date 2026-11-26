#pragma once

#include "natalie/abstract_method_object.hpp"

namespace Natalie {

class MethodObject : public AbstractMethodObject {
public:
    static MethodObject *create(Value object, Method *method) {
        return new MethodObject { object, method };
    }

    static MethodObject *create(Value object, Method *method, SymbolObject *method_missing_name) {
        return new MethodObject { object, method, method_missing_name };
    }

    Value receiver() const { return m_object; }
    SymbolObject *missing_name() const { return m_method_missing_name; }
    Value ltlt(Env *, Value);
    Value gtgt(Env *, Value);

    virtual ProcObject *to_proc(Env *env) override;

    Value call(Env *, Args &&, Block *);

    virtual void visit_children(Visitor &visitor) const override final {
        AbstractMethodObject::visit_children(visitor);
        visitor.visit(m_object);
        visitor.visit(m_method);
        visitor.visit(m_method_missing_name);
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<MethodObject {h} method={}>", this, m_object.dbg_inspect(indent));
    }

private:
    Rust::Status call_checked(Env *, Args &&, Block *, std::exception_ptr *, uint64_t *) noexcept;

    MethodObject(Value object, Method *method)
        : AbstractMethodObject { Object::Type::Method, GlobalEnv::the()->Object()->const_fetch("Method"_s).as_class(), method }
        , m_object { object } { }

    MethodObject(Value object, Method *method, SymbolObject *method_missing_name)
        : MethodObject { object, method } {
        m_method_missing_name = method_missing_name;
    }

    Value m_object;
    SymbolObject *m_method_missing_name { nullptr };
};
}
