use crate::{nat_rust_visit_cell, Status};
use core::ffi::c_void;

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct LexicalScopeData {
    parent: Option<ScopeRef>,
    module: *mut c_void,
}

const _: () = assert!(core::mem::size_of::<LexicalScopeData>() <= 2 * core::mem::size_of::<*mut c_void>());
const _: () = assert!(core::mem::align_of::<LexicalScopeData>() <= core::mem::align_of::<*mut c_void>());


/// The enclosing scope and the module of a lexical scope.
pub(crate) fn links(scope: ScopeRef) -> (Option<ScopeRef>, *mut c_void) {
    let data = unsafe { &*lexical_scope_data(scope) };
    (data.parent, data.module)
}

/// # Safety
///
/// The payload and visitor must be live, and the outcome slots must be valid.
pub(crate) unsafe fn nat_rust_drop_lexical_scope(data: *mut LexicalScopeData) {
    unsafe { data.drop_in_place() };
}

/// # Safety
///
/// The payload and visitor must be live, and the outcome slots must be valid.
pub(crate) unsafe fn nat_rust_trace_lexical_scope(
    data: *const LexicalScopeData,
    visitor: *mut c_void,
    payload: *mut u64,
) -> Status {
    let data = unsafe { &*data };
    let status = unsafe { nat_rust_visit_cell(visitor, crate::gc::cell_ptr(data.parent), payload) };
    if !matches!(status, Status::Ok) {
        return status;
    }
    unsafe { nat_rust_visit_cell(visitor, data.module, payload) }
}

fn lexical_scope_data(scope: ScopeRef) -> *mut LexicalScopeData {
    unsafe { core::ptr::addr_of_mut!((*scope.as_ptr()).data) }
}

// CellKind::LexicalScope in gc/cell.hpp.
const LEXICAL_SCOPE_KIND: u8 = 8;
#[repr(C)]
pub(crate) struct LexicalScopeCell {
    header: crate::gc::CellHeader,
    data: LexicalScopeData,
}

unsafe impl crate::gc::CellType for LexicalScopeCell {
    const KIND: u8 = LEXICAL_SCOPE_KIND;
}

/// A live lexical scope cell.
pub(crate) type ScopeRef = crate::gc::CellRef<LexicalScopeCell>;

const _: () = assert!(core::mem::offset_of!(LexicalScopeCell, data) == 8);
const LEXICAL_SCOPE_SIZE: usize = core::mem::size_of::<LexicalScopeCell>();

/// A new lexical scope for `module` nested in `parent`.
pub(crate) fn allocate_lexical_scope(parent: Option<ScopeRef>, module: *mut c_void) -> ScopeRef {
    let _lock = crate::gc::GcLock::new();
    let cell = crate::gc::nat_rust_heap_allocate(LEXICAL_SCOPE_SIZE);
    if cell.is_null() {
        crate::abort();
    }
    unsafe {
        cell.write(LEXICAL_SCOPE_KIND);
        core::ptr::addr_of_mut!((*cell.cast::<LexicalScopeCell>()).data).write(LexicalScopeData { parent, module });
    }
    unsafe { ScopeRef::new_unchecked(cell.cast()) }
}
