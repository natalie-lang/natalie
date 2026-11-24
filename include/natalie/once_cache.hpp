#pragma once

#include "natalie/gc/cell.hpp"

namespace Natalie::Rust {
struct OnceCache;
void visit_once_roots(Cell::Visitor &);
}
