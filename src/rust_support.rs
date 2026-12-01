#![no_std]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};

extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(pointer: *mut u8);
    fn posix_memalign(pointer: *mut *mut u8, alignment: usize, size: usize) -> core::ffi::c_int;
    fn abort() -> !;
}

struct Malloc;

unsafe impl GlobalAlloc for Malloc {
    /// # Safety
    ///
    /// Same contract as `GlobalAlloc::alloc`: `layout` has a non-zero size.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 16 {
            return unsafe { malloc(layout.size()) };
        }
        let mut pointer = core::ptr::null_mut();
        if unsafe { posix_memalign(&mut pointer, layout.align(), layout.size()) } != 0 {
            return core::ptr::null_mut();
        }
        pointer
    }

    /// # Safety
    ///
    /// Same contract as `GlobalAlloc::dealloc`: `pointer` came from `alloc` on this
    /// allocator and is not used afterward.
    unsafe fn dealloc(&self, pointer: *mut u8, _: Layout) {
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
