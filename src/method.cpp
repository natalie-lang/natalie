#include "natalie.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

extern "C" Rust::Status nat_rust_finish_method(Env *, int64_t, Rust::Status, uint64_t *, Rust::CheckedExit *, std::exception_ptr *) noexcept;

extern "C" bool nat_rust_is_return_jump(uint64_t exception) noexcept {
    return reinterpret_cast<ExceptionObject *>(exception)->local_jump_error_type() == LocalJumpErrorType::Return;
}

extern "C" Rust::Status nat_rust_method_exit_value(Env *env, uint64_t exception, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture([&] { return nat_llvm_pack(reinterpret_cast<ExceptionObject *>(exception)->send(env, "exit_value"_s)); }, native_exception, payload);
}

Value Method::call(Env *env, Value self, Args &&args, Block *block, Rust::CheckedExit *exit) const {
    assert(m_fn);

    // Bodies compiled as blocks do not enforce positional method arity.
    // Parameter descriptors retain the full bounds, including optional args.
    if (has_env() && m_parameters) {
        size_t min = 0;
        size_t max = 0;
        bool rest = false;
        bool keywords = false;
        Vector<String> required_keywords;
        for (auto param = m_parameters; param->kind != ParamKind::End; ++param) {
            switch (param->kind) {
            case ParamKind::Req:
                ++min;
                ++max;
                break;
            case ParamKind::Opt:
                ++max;
                break;
            case ParamKind::Rest:
                rest = true;
                break;
            case ParamKind::KeyReq:
                required_keywords.push(String(param->name));
                [[fallthrough]];
            case ParamKind::Key:
            case ParamKind::KeyRest:
            case ParamKind::NoKey:
                keywords = true;
                break;
            default:
                break;
            }
        }
        if (rest)
            args.ensure_argc_at_least(env, min, keywords, required_keywords);
        else if (min == max)
            args.ensure_argc_is(env, min, keywords, required_keywords);
        else
            args.ensure_argc_between(env, min, max, keywords, required_keywords);
    }

    Env *closure_env = nullptr;
    if (has_env())
        closure_env = m_env;
    Env e { closure_env };
    e.set_caller(env);
    e.set_method(this);
    e.set_lexical_scope(m_lexical_scope);
    e.set_file(env->file());
    e.set_line(env->line());
    e.set_block(block);

    if (m_self)
        self = m_self.value();

    auto with_calling_env = [&](auto invoke) {
        if (block && !block->calling_env()) {
            Defer clear_calling_env([&]() {
                block->clear_calling_env();
            });
            block->set_calling_env(env);
            return invoke();
        }
        return invoke();
    };
    auto call_fn = [&] { return with_calling_env([&] { return m_fn(&e, self, std::move(args), block); }); };
    if (!m_checked_fn && m_break_point != -1 && m_break_point <= 0)
        return call_fn();

    std::exception_ptr native_exception;
    uint64_t payload;
    auto status = m_checked_fn
        ? with_calling_env([&] { return m_checked_fn(&e, self, std::move(args), block, &native_exception, &payload); })
        : Rust::capture([&] { return nat_llvm_pack(call_fn()); }, &native_exception, &payload);
    if (status != Rust::Status::Ok)
        status = nat_rust_finish_method(env, m_break_point, status, &payload, m_checked_fn ? exit : nullptr, &native_exception);
    return nat_llvm_unpack(Rust::unwrap(status, payload, native_exception));
}

ArrayObject *Method::parameters_array(Env *env) const {
    return parameters_to_array(env, m_parameters, m_arity);
}

// When params is nullptr, synthesize from arity the way MRI does for
// attr_reader/attr_writer/fixed-arity C methods.
ArrayObject *parameters_to_array(Env *env, const ParamDescriptor *params, int arity, bool as_proc) {
    auto array = ArrayObject::create();
    if (!params) {
        if (arity < 0) {
            auto rest = ArrayObject::create();
            rest->push("rest"_s);
            array->push(rest);
        } else {
            for (int i = 0; i < arity; ++i) {
                auto pair = ArrayObject::create();
                pair->push(as_proc ? "opt"_s : "req"_s);
                array->push(pair);
            }
        }
        return array;
    }
    for (auto *p = params; p->kind != ParamKind::End; ++p) {
        auto pair = ArrayObject::create();
        SymbolObject *kind_sym = nullptr;
        switch (p->kind) {
        case ParamKind::Req:
            kind_sym = as_proc ? "opt"_s : "req"_s;
            break;
        case ParamKind::Opt:
            kind_sym = "opt"_s;
            break;
        case ParamKind::Rest:
            kind_sym = "rest"_s;
            break;
        case ParamKind::KeyReq:
            kind_sym = "keyreq"_s;
            break;
        case ParamKind::Key:
            kind_sym = "key"_s;
            break;
        case ParamKind::KeyRest:
            kind_sym = "keyrest"_s;
            break;
        case ParamKind::NoKey:
            kind_sym = "nokey"_s;
            break;
        case ParamKind::Block:
            kind_sym = "block"_s;
            break;
        case ParamKind::End:
            continue;
        }
        pair->push(kind_sym);
        if (p->name)
            pair->push(SymbolObject::intern(p->name));
        array->push(pair);
    }
    return array;
}
}
