#pragma once

#include "natalie/forward.hpp"
#include "natalie/value.hpp"

#ifdef fileno
#undef fileno
#endif

namespace Natalie {

// IO and File objects are laid out by src/io_object.rs. These wrap its entry
// points.

enum IoFMode : int {
    FMODE_READABLE = 0x1,
    FMODE_WRITABLE = 0x2,
    FMODE_SYNC = 0x4,
};

Value io_new_standard_stream(int fileno, int fmode);
int io_fileno(Value io);
void build_io_constants(ClassObject *klass);
void build_file_constants(ModuleObject *file_constants);

}
