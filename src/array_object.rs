use crate::{read_outcome, write_outcome, Block, RubyResult, Status};
use core::ffi::c_void;

// Tagged Ruby values from include/natalie/llvm_runtime.hpp.
const FALSE: u64 = 0;
const NIL: u64 = 4;

extern "C" {
    fn nat_rust_array_get(array: *mut c_void, index: usize, value: *mut u64) -> bool;
    fn nat_rust_array_replace_element(array: *mut c_void, index: usize, value: u64);
    fn nat_rust_array_comparison(
        env: *mut c_void,
        left: u64,
        right: u64,
        block_result: *const u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_array_pair(
        first: u64,
        second: u64,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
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

fn is_truthy(value: u64) -> bool {
    value != FALSE && value != NIL
}

fn drop_while(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    // The block can mutate the array, so read its current contents each time.
    while let Some(element) = array.get(index) {
        let result = block.run(&[element])?;
        if !is_truthy(result) {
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
        let mapped = block.run(&[element])?;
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

fn filter(copy: Array, block: &mut Block, keep_truthy: bool) -> RubyResult<u64> {
    let mut read = 0;
    let mut write = 0;
    // Callbacks can mutate the receiver, but only this function sees the copy.
    while let Some(element) = copy.get(read) {
        if is_truthy(block.run(&[element])?) == keep_truthy {
            if read != write {
                unsafe { nat_rust_array_replace_element(copy.0, write, element) };
            }
            write = write.wrapping_add(1);
        }
        read = read.wrapping_add(1);
    }
    Ok(write as u64)
}

/// # Safety
///
/// The runtime must provide a live environment, block and private array copy,
/// initialized native exception storage, and writable storage for the payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_filter(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    copy: *mut c_void,
    keep_truthy: bool,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(filter(Array(copy), &mut block, keep_truthy), payload) }
}

fn compare(block: &mut Block, left: u64, right: u64) -> RubyResult<i64> {
    let block_result = if block.block.is_null() {
        None
    } else {
        Some(block.run(&[left, right])?)
    };
    let mut payload = 0;
    let status = unsafe {
        nat_rust_array_comparison(
            block.env,
            left,
            right,
            block_result.as_ref().map_or(core::ptr::null(), |value| value),
            block.native_exception,
            &mut payload,
        )
    };
    Ok(read_outcome(status, payload)? as i64)
}

fn minmax(array: Array, block: &mut Block) -> RubyResult<u64> {
    let (min, max) = if let Some(first) = array.get(0) {
        let mut min = first;
        let mut max = first;
        let mut index = 1;
        while let Some(item) = array.get(index) {
            if compare(block, item, max)? > 0 {
                max = item;
            }
            if compare(block, item, min)? < 0 {
                min = item;
            }
            index = index.wrapping_add(1);
        }
        (min, max)
    } else {
        (NIL, NIL)
    };

    let mut payload = 0;
    let status = unsafe { nat_rust_array_pair(min, max, block.native_exception, &mut payload) };
    read_outcome(status, payload)
}

/// # Safety
///
/// The runtime must provide a live environment and array, initialized native
/// exception storage, and writable storage for the payload. A non-null block
/// must be live until the method returns.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_minmax(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(minmax(Array(array), &mut block), payload) }
}
