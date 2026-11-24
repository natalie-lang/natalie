#include "natalie/gc_module.hpp"

namespace Natalie {

bool GCModule::disable() {
    return !Heap::the().gc_disable();
}

bool GCModule::enable() {
    return !Heap::the().gc_enable();
}

Value GCModule::dump() {
    Heap::the().dump();
    return Value::nil();
}

}
