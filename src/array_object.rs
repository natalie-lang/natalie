use crate::{write_outcome, Block, RubyResult, Status};
use core::ffi::c_void;

// Tagged Ruby values from include/natalie/llvm_runtime.hpp.
const FALSE: u64 = 0;
const NIL: u64 = 4;

extern "C" {
    fn nat_rust_array_get(array: *mut c_void, index: usize, value: *mut u64) -> bool;
    fn nat_rust_array_replace_element(array: *mut c_void, index: usize, value: u64);
}

// The C++ entry points supply live array handles for the duration of each call.
struct Array(*mut c_void);

impl Array {
    fn get(&self, index: usize) -> Option<u64> {
        let mut element = 0;
        if unsafe { nat_rust_array_get(self.0, index, &mut element) } {
            Some(element)
        } else {
            None
        }
    }
}

fn drop_while(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    // The block can mutate the array, so read its current contents each time.
    while let Some(element) = array.get(index) {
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
    unsafe { write_outcome(drop_while(Array(array), &mut block), payload) }
}

fn map(copy: Array, block: &mut Block) -> RubyResult<()> {
    let mut index = 0;
    while let Some(element) = copy.get(index) {
        let mapped = block.run(Some(element))?;
        // The copy is private to map, so the block cannot change its length.
        unsafe { nat_rust_array_replace_element(copy.0, index, mapped) };
        index = index.wrapping_add(1);
    }
    Ok(())
}

/// # Safety
///
/// The runtime must provide a live environment, block and private array copy,
/// initialized native exception storage, and writable storage for the payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_map(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    copy: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(map(Array(copy), &mut block).map(|()| 0), payload) }
}
