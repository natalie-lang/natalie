#include "natalie.hpp"

namespace Natalie {

// Rust reads these fields at fixed offsets (see the accessors next to each
// state block in src/*.rs).
struct ObjectLayout {
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Winvalid-offsetof"
    static_assert(offsetof(Backtrace, m_data) == 8);
    static_assert(offsetof(DirObject, m_dir) == 48);
    static_assert(offsetof(Constant, m_data) == 8);
    static_assert(offsetof(Block, m_references) == 8);
    static_assert(offsetof(GlobalVariableInfo, m_data) == 8);
    static_assert(offsetof(IClassObject, m_data) == 184);
    static_assert(offsetof(IoBufferObject, m_state) == 48);
    static_assert(offsetof(LexicalScope, m_data) == 8);
    static_assert(offsetof(IoObject, m_state) == 48);
    static_assert(offsetof(RandomObject, m_state) == 48);
    static_assert(offsetof(ThreadGroupObject, m_state) == 48);
    static_assert(offsetof(ModuleObject, m_ancestry) == 88);
    static_assert(offsetof(ModuleObject, m_identity) == 56);
    static_assert(offsetof(RegexpObject, m_data) == 48);
    static_assert(offsetof(ThrowCatchException, m_data) == 8);
    static_assert(offsetof(TimeObject, m_state) == 48);
    static_assert(offsetof(Thread::MutexObject, m_state) == 112);
    static_assert(offsetof(EncodingConverterObject, m_state) == 48);
    static_assert(offsetof(StringObject, m_string) == 48);
    static_assert(TM::String::bytes_offset() == 0 && TM::String::length_offset() == 8);
    static_assert(offsetof(StringObject, m_encoding) == 72 && sizeof(NonNullPtr<EncodingObject>) == 8);
    static_assert(offsetof(StringObject, m_chilled) == 80 && sizeof(StringObject::Chilled) == 4);
    static_assert(offsetof(EncodingObject, m_num) == 72 && sizeof(Encoding) == 8);
    static_assert(offsetof(FiberObject, m_status) == 152 && sizeof(FiberObject::Status) == 4);
    static_assert(offsetof(FiberObject, m_previous_fiber) == 184);
    static_assert(offsetof(ThreadObject, m_terminal_exception) == 104 && sizeof(std::atomic<ExceptionObject *>) == 8);
    static_assert(sizeof(Env) == 144 && offsetof(Env, m_references) == 8 && offsetof(Env, m_file) == 120);
    static_assert(offsetof(Env, m_line) == 128 && offsetof(Env, m_code_location_transparent) == 136);
    static_assert(static_cast<int>(CellKind::Env) == 4 && offsetof(Cell, m_kind) == 0);
#pragma GCC diagnostic pop
};

}
