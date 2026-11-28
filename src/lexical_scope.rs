use crate::{nat_rust_visit_cell, Status};
use core::ffi::c_void;

#[derive(Clone, Copy)]
pub(crate) struct LexicalScopeData {
    parent: *mut c_void,
    module: *mut c_void,
}

const _: () = assert!(core::mem::size_of::<LexicalScopeData>() <= 2 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<LexicalScopeData>() <= core::mem::align_of::<*mut c_void>());

extern "C" {
}

// The native cell supplies aligned storage. Its constructor initializes the
// payload before publication and its destructor drops it once.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_init_lexical_scope(
    data: *mut LexicalScopeData,
    parent: *mut c_void,
    module: *mut c_void,
) {
    unsafe { data.write(LexicalScopeData { parent, module }) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_copy_lexical_scope(
    destination: *mut LexicalScopeData,
    source: *const LexicalScopeData,
) {
    let links = unsafe { *source };
    unsafe { destination.write(links) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_lexical_scope(data: *mut LexicalScopeData) {
    unsafe { data.drop_in_place() };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_lexical_scope_links(
    data: *const LexicalScopeData,
    module: *mut *mut c_void,
) -> *mut c_void {
    let data = unsafe { &*data };
    unsafe { module.write(data.module) };
    data.parent
}

// The scope must point to a live, initialized native cell.
pub(crate) unsafe fn links(scope: *const c_void) -> (*mut c_void, *mut c_void) {
    let data = unsafe { &*lexical_scope_data(scope).cast::<LexicalScopeData>() };
    (data.parent, data.module)
}

/// # Safety
///
/// The payload and visitor must be live, and the outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_lexical_scope(
    data: *const LexicalScopeData,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_cell(visitor, data.parent, native_exception, payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_cell(visitor, data.module, native_exception, payload) }
}

// object_layout.cpp checks this offset.
unsafe fn lexical_scope_data(scope: *const c_void) -> *const c_void {
    (scope as *const u8).wrapping_add(8) as *const c_void
}

// CellKind::LexicalScope in gc/cell.hpp.
const LEXICAL_SCOPE_KIND: u8 = 8;
const LEXICAL_SCOPE_DATA_OFFSET: usize = 8;
const LEXICAL_SCOPE_SIZE: usize = LEXICAL_SCOPE_DATA_OFFSET + core::mem::size_of::<LexicalScopeData>();

/// A new lexical scope for `module` nested in `parent`.
pub(crate) fn allocate_lexical_scope(parent: *mut c_void, module: *mut c_void) -> *mut c_void {
    extern "C" {
        fn abort() -> !;
        fn nat_rust_heap_allocate(size: usize) -> *mut u8;
    }
    let _lock = crate::gc::GcLock::new();
    let cell = unsafe { nat_rust_heap_allocate(LEXICAL_SCOPE_SIZE) };
    if cell.is_null() {
        unsafe { abort() };
    }
    unsafe {
        cell.write(LEXICAL_SCOPE_KIND);
        nat_rust_init_lexical_scope(cell.wrapping_add(LEXICAL_SCOPE_DATA_OFFSET).cast(), parent, module);
    }
    cell.cast()
}
