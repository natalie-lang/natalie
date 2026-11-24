use crate::Status;
use core::{ffi::c_void, mem::size_of};

// C++ initializes the worklist to empty and owns it for one collection.
#[repr(C)]
pub(crate) struct MarkStack {
    cells: *mut *const c_void,
    length: usize,
    capacity: usize,
}

#[repr(C)]
pub(crate) struct SweepCell {
    cell: *mut c_void,
    marked: bool,
    collectible: bool,
}

#[repr(C)]
pub(crate) struct SweepStats {
    live: usize,
    dead: usize,
}

extern "C" {
    fn realloc(address: *mut c_void, size: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn nat_rust_visit_marked_cell(
        visitor: *mut c_void,
        cell: *const c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_read_sweep_cell(
        sweep: *mut c_void,
        index: usize,
        state: *mut SweepCell,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_unmark_sweep_cell(cell: *mut c_void);
    fn nat_rust_reclaim_sweep_cell(
        sweep: *mut c_void,
        cell: *mut c_void,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

/// # Safety
///
/// The caller holds the heap lock and keeps the block, its occupancy map, and
/// exception outputs live. Reclaiming a slot may change the map. When non-null,
/// stats points to initialized totals for this collection.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_sweep_block(
    sweep: *mut c_void,
    occupied: *const bool,
    length: usize,
    stats: *mut SweepStats,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut state = SweepCell {
        cell: core::ptr::null_mut(),
        marked: false,
        collectible: false,
    };
    let mut index = 0;
    while index < length {
        let slot = index;
        index = index.wrapping_add(1);
        if !unsafe { occupied.add(slot).read() } {
            continue;
        }
        let status = unsafe {
            nat_rust_read_sweep_cell(sweep, slot, &mut state, native_exception, payload)
        };
        if !matches!(status, Status::Ok) {
            return status;
        }
        if !state.marked && state.collectible {
            let status = unsafe {
                nat_rust_reclaim_sweep_cell(sweep, state.cell, native_exception, payload)
            };
            if !matches!(status, Status::Ok) {
                return status;
            }
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.dead = stats.dead.wrapping_add(1);
            }
        } else {
            unsafe { nat_rust_unmark_sweep_cell(state.cell) };
            if let Some(stats) = unsafe { stats.as_mut() } {
                stats.live = stats.live.wrapping_add(1);
            }
        }
    }
    Status::Ok
}

impl MarkStack {
    fn push(&mut self, cell: *const c_void) -> bool {
        if self.length == self.capacity && !self.grow() {
            return false;
        }
        unsafe { self.cells.add(self.length).write(cell) };
        self.length = self.length.wrapping_add(1);
        true
    }

    fn grow(&mut self) -> bool {
        const MAX_CELLS: usize = isize::MAX as usize / size_of::<*const c_void>();

        if self.capacity == MAX_CELLS {
            return false;
        }
        let capacity = self.capacity.saturating_mul(2).max(64).min(MAX_CELLS);
        let bytes = capacity.wrapping_mul(size_of::<*const c_void>());
        // This storage belongs to the collector and never triggers a Ruby GC.
        let cells = unsafe { realloc(self.cells.cast(), bytes) }.cast::<*const c_void>();
        if cells.is_null() {
            return false;
        }
        self.cells = cells;
        self.capacity = capacity;
        true
    }

    fn pop(&mut self) -> Option<*const c_void> {
        if self.length == 0 {
            return None;
        }
        self.length = self.length.wrapping_sub(1);
        Some(unsafe { self.cells.add(self.length).read() })
    }
}

impl Drop for MarkStack {
    fn drop(&mut self) {
        unsafe { free(self.cells.cast()) };
    }
}

/// # Safety
///
/// The caller drops its live worklist exactly once, after all visitation ends.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_drop_mark_stack(stack: *mut MarkStack) {
    unsafe { stack.drop_in_place() };
}

/// # Safety
///
/// The caller exclusively owns the worklist and the cell remains live until
/// marking completes.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_push_mark_cell(
    stack: *mut MarkStack,
    cell: *const c_void,
) -> bool {
    unsafe { (&mut *stack).push(cell) }
}

/// # Safety
///
/// The caller keeps the worklist, visitor, and output slots live. The visitor
/// may enqueue more cells in this same worklist.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_mark_cells(
    stack: *mut MarkStack,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    loop {
        // Finish borrowing the worklist before visiting children, since the
        // callback can grow it.
        let Some(cell) = (unsafe { (&mut *stack).pop() }) else {
            return Status::Ok;
        };
        let status =
            unsafe { nat_rust_visit_marked_cell(visitor, cell, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
    }
}
