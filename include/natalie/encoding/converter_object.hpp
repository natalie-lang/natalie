#pragma once

#include "natalie/class_object.hpp"
#include "natalie/encoding_object.hpp"
#include "natalie/object.hpp"
#include "natalie/string_object.hpp"

namespace Natalie {

// Keep in sync with ConverterState in src/encoding/converter.rs. Null strings
// are empty.
struct ConverterState {
    EncodingObject *source { nullptr };
    EncodingObject *destination { nullptr };
    StringObject *replacement { nullptr };
    StringObject *input_buffer { nullptr };
    StringObject *output_buffer { nullptr };
    StringObject *error_bytes { nullptr };
    StringObject *readagain { nullptr };
    StringObject *last_readagain { nullptr };
    EncodingObject *error_source { nullptr };
    EncodingObject *error_destination { nullptr };
    int64_t error_codepoint { -1 };
    int32_t flags { 0 };
    int32_t last_result { 3 }; // source_buffer_empty
    bool finished { false };
    bool needs_bom { false };
};

class EncodingConverterObject : public Object {
public:
    EncodingConverterObject(ClassObject *klass)
        : Object { Object::Type::EncodingConverter, klass } { }

    ConverterState *state() { return &m_state; }

    virtual void visit_children(Visitor &visitor) const override final {
        Object::visit_children(visitor);
        visitor.visit(m_state.source);
        visitor.visit(m_state.destination);
        visitor.visit(m_state.replacement);
        visitor.visit(m_state.input_buffer);
        visitor.visit(m_state.output_buffer);
        visitor.visit(m_state.error_bytes);
        visitor.visit(m_state.readagain);
        visitor.visit(m_state.last_readagain);
        visitor.visit(m_state.error_source);
        visitor.visit(m_state.error_destination);
    }

    virtual TM::String dbg_inspect(int indent = 0) const override {
        return TM::String::format("<EncodingConverterObject {h}>", this);
    }

private:
    ConverterState m_state {};
};

}
