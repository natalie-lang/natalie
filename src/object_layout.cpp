#include "natalie.hpp"
#include "natalie/local_variables.hpp"

namespace Natalie {

// Compiled code emits parameter tables with this layout and these kinds.
static_assert(sizeof(ParamDescriptor) == 16 && offsetof(ParamDescriptor, name) == 8);
static_assert(static_cast<int>(ParamKind::Req) == 1 && static_cast<int>(ParamKind::Opt) == 2
    && static_cast<int>(ParamKind::Rest) == 3 && static_cast<int>(ParamKind::KeyReq) == 4
    && static_cast<int>(ParamKind::Key) == 5 && static_cast<int>(ParamKind::KeyRest) == 6
    && static_cast<int>(ParamKind::NoKey) == 7 && static_cast<int>(ParamKind::Block) == 8);

// Rust reads these fields at fixed offsets (see the accessors next to each
// state block in src/*.rs).
struct ObjectLayout {
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Winvalid-offsetof"
    static_assert(offsetof(Cell, m_stack_marked) == 1);
    static_assert(offsetof(Backtrace, m_data) == 8);
    static_assert(offsetof(Constant, m_data) == 8 && sizeof(Constant) == 72 && static_cast<int>(CellKind::Constant) == 3);
    static_assert(offsetof(GlobalVariableInfo, m_data) == 8);
    static_assert(sizeof(Block::Data) == 56 && sizeof(Method::Data) == 152 && sizeof(GlobalEnv::Data) == 176);
    static_assert(sizeof(Object) + sizeof(ModuleData) + sizeof(Rust::ClassData) == 184);
    static_assert(offsetof(LexicalScope, m_data) == 8);
    static_assert(sizeof(Object) + offsetof(ModuleData, ancestry) == 88);
    static_assert(sizeof(Object) + offsetof(ModuleData, identity) == 56);
    static_assert(sizeof(Object) == 48 && offsetof(ModuleData, constants) == 0 && offsetof(ModuleData, methods) == 88 && offsetof(ModuleData, class_vars) == 96);
    static_assert(offsetof(ThrowCatchException, m_data) == 8);
    static_assert(TM::String::bytes_offset() == 0 && TM::String::length_offset() == 8 && sizeof(TM::String) == 24);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, status) == 176 && sizeof(FiberObject::Status) == 4);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, attributes) == 80);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, previous_fiber) == 208 && sizeof(FiberObject::Data) == 232);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, module_eval_scope) == 224);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, instance_eval_scope) == 232 && sizeof(Object) + offsetof(FiberObject::Data, missing_dispatch) == 240);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, match_scopes) == 248);
    static_assert(sizeof(Object) + offsetof(FiberObject::Data, thread_storage) == 144);
    static_assert(offsetof(FiberObject::Data, coroutine) == 64 && offsetof(FiberObject::Data, asan_stack_size) == 120);
    static_assert(offsetof(FiberObject::Data, args) == 136 && offsetof(FiberObject::Data, error) == 216);
    static_assert(sizeof(Object) + offsetof(ThreadObject::Data, terminal_exception) == 80 && sizeof(std::atomic<ExceptionObject *>) == 8);
    static_assert(offsetof(ThreadObject::Data, group) == 96 && offsetof(ThreadObject::Data, sleeping) == 180 && offsetof(ThreadObject::Data, fiber_scheduler) == 208);
    static_assert(static_cast<int>(ThreadObject::Status::Created) == 0 && static_cast<int>(ThreadObject::Status::Active) == 1 && static_cast<int>(ThreadObject::Status::Aborting) == 2);
    static_assert(sizeof(Env) == 144 && offsetof(Env, m_references) == 8 && offsetof(Env, m_file) == 120);
    static_assert(offsetof(Env, m_line) == 128 && offsetof(Env, m_code_location_transparent) == 136);
    static_assert(static_cast<int>(CellKind::Env) == 4 && offsetof(Cell, m_kind) == 0);
    static_assert(static_cast<int>(CellKind::LocalVariables) == 9 && sizeof(LocalVariables) == 32 && offsetof(LocalVariables, m_values) == 8);
#pragma GCC diagnostic pop
};

}
