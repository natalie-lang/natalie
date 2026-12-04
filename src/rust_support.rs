#![no_std]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(pointer: *mut u8);
    fn posix_memalign(pointer: *mut *mut u8, alignment: usize, size: usize) -> core::ffi::c_int;
    fn abort() -> !;
}

// Track large Rust backing allocations, where a small number of buffers can
// consume substantial memory without filling the collector's object slots.
const TRACKED_ALLOCATION_MINIMUM: usize = 4 * 1024;
static LIVE_BACKING_BYTES: AtomicUsize = AtomicUsize::new(0);

#[no_mangle]
pub extern "C" fn nat_rust_live_backing_bytes() -> usize {
    LIVE_BACKING_BYTES.load(Ordering::Relaxed)
}

struct Malloc;

unsafe impl GlobalAlloc for Malloc {
    /// # Safety
    ///
    /// Same contract as `GlobalAlloc::alloc`: `layout` has a non-zero size.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = if layout.align() <= 16 {
            unsafe { malloc(layout.size()) }
        } else {
            let mut aligned = core::ptr::null_mut();
            if unsafe { posix_memalign(&mut aligned, layout.align(), layout.size()) } != 0 {
                return core::ptr::null_mut();
            }
            aligned
        };
        if !pointer.is_null() && layout.size() >= TRACKED_ALLOCATION_MINIMUM {
            LIVE_BACKING_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        pointer
    }

    /// # Safety
    ///
    /// Same contract as `GlobalAlloc::dealloc`: `pointer` came from `alloc` on this
    /// allocator and is not used afterward.
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if layout.size() >= TRACKED_ALLOCATION_MINIMUM {
            LIVE_BACKING_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        unsafe { free(pointer) };
    }
}

#[global_allocator]
static ALLOCATOR: Malloc = Malloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { abort() }
}

// The prebuilt core and alloc carry unwind tables that name this routine.
// Panics abort, so nothing ever unwinds through it.
#[no_mangle]
extern "C" fn rust_eh_personality() {}
