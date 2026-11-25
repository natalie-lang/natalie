#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie::Thread::Backtrace {

struct LocationValues {
    uint64_t path;
    uint64_t label;
    uint64_t line;
};

extern "C" void nat_rust_write_backtrace_location(void *, uint64_t path, uint64_t label, uint64_t line) noexcept;
extern "C" void nat_rust_read_backtrace_location(const void *, LocationValues *) noexcept;
extern "C" Rust::Status nat_rust_trace_backtrace_location(const void *, Cell::Visitor *, std::exception_ptr *, uint64_t *) noexcept;

LocationObject::LocationObject()
    : LocationObject { GlobalEnv::the()->Object()->const_fetch("Thread"_s).as_class()->const_fetch("Backtrace"_s).as_module()->const_fetch("Location"_s).as_class() } { }

LocationObject::LocationObject(ClassObject *klass)
    : Object { Object::Type::ThreadBacktraceLocation, klass } {
    nat_rust_write_backtrace_location(m_data, NIL_VALUE, NIL_VALUE, NIL_VALUE);
}

LocationObject::LocationObject(const String &source_location, const String &file, size_t line)
    : LocationObject { file.c_str(), file.size(), source_location.c_str(), source_location.size(), line } { }

LocationObject::LocationObject(const char *file, size_t file_len, const char *label, size_t label_len, size_t line)
    : LocationObject {} {
    auto *source = StringObject::create(label, label_len);
    auto *path = StringObject::create(file, file_len);
    nat_rust_write_backtrace_location(m_data, nat_llvm_pack(path), nat_llvm_pack(source), nat_llvm_pack(Value::integer(line)));
}

Value LocationObject::path() const {
    LocationValues values;
    nat_rust_read_backtrace_location(m_data, &values);
    return nat_llvm_unpack(values.path);
}

Value LocationObject::label() const {
    LocationValues values;
    nat_rust_read_backtrace_location(m_data, &values);
    return nat_llvm_unpack(values.label);
}

Value LocationObject::lineno() const {
    LocationValues values;
    nat_rust_read_backtrace_location(m_data, &values);
    return nat_llvm_unpack(values.line);
}

Value LocationObject::absolute_path(Env *env) const {
    return FileObject::expand_path(env, path(), DirObject::pwd(env));
}

StringObject *LocationObject::inspect(Env *env) const {
    return to_s()->inspect(env);
}

StringObject *LocationObject::to_s() const {
    LocationValues values;
    nat_rust_read_backtrace_location(m_data, &values);
    auto path = nat_llvm_unpack(values.path);
    auto label = nat_llvm_unpack(values.label);
    auto line = nat_llvm_unpack(values.line);
    if (path.is_nil())
        return StringObject::format("{}:{}:in `{}'", path, line, label);
    return StringObject::format("{}:{}:in `{}'", path.as_string(), line, label.as_string());
}

void LocationObject::visit_children(Visitor &visitor) const {
    Object::visit_children(visitor);
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_trace_backtrace_location(m_data, &visitor, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
}

}
