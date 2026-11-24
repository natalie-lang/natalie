use crate::{write_outcome, Block, RubyResult, Status};
use core::ffi::c_void;

// Tagged Ruby values from include/natalie/llvm_runtime.hpp.
const FALSE: u64 = 0;
const NIL: u64 = 4;

extern "C" {
    fn nat_rust_array_get(array: *mut c_void, index: usize, value: *mut u64) -> bool;
}

unsafe fn drop_while(array: *mut c_void, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    let mut element = 0;
    // The block can mutate the array, so read its current contents each time.
    while unsafe { nat_rust_array_get(array, index, &mut element) } {
        let result = block.run(Some(element))?;
        if result == FALSE || result == NIL {
            break;
        }
        // A valid index into an array of machine words is below usize::MAX.
        index = index.wrapping_add(1);
    }
    Ok(index as u64)
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_drop_while(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(drop_while(array, &mut block), payload) }
}
