use crate::{
    read_outcome, read_value_outcome, write_outcome, write_value_outcome, Block, ExceptionScope,
    RubyExit, RubyResult, Status, Value,
};
use core::ffi::c_void;

extern "C" {
    fn nat_rust_array_size(array: *mut c_void) -> usize;
    fn nat_rust_array_get(array: *mut c_void, index: usize, value: *mut Value) -> bool;
    fn nat_rust_array_replace_element(array: *mut c_void, index: usize, value: Value);
    fn nat_rust_array_store(
        env: *mut c_void,
        array: *mut c_void,
        index: usize,
        value: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_array_erase_range(
        env: *mut c_void,
        array: *mut c_void,
        start: usize,
        end: usize,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_array_comparison(
        env: *mut c_void,
        left: Value,
        right: Value,
        block_result: *const Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
    fn nat_rust_array_pair(
        first: Value,
        second: Value,
        native_exception: *mut c_void,
        payload: *mut u64,
    ) -> Status;
}

// The C++ entry points supply live array handles for the duration of each call.
struct Array(*mut c_void);

impl Array {
    fn len(&self) -> usize {
        unsafe { nat_rust_array_size(self.0) }
    }

    fn get(&self, index: usize) -> Option<Value> {
        let mut element = Value::NIL;
        if unsafe { nat_rust_array_get(self.0, index, &mut element) } {
            Some(element)
        } else {
            None
        }
    }

    fn store(&self, block: &Block, index: usize, element: Value) -> RubyResult<()> {
        let mut payload = 0;
        let status = unsafe {
            nat_rust_array_store(
                block.env,
                self.0,
                index,
                element,
                block.native_exception,
                &mut payload,
            )
        };
        read_outcome(status, payload).map(|_| ())
    }
}

fn each(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        block.run(&[element])?;
        index = index.wrapping_add(1);
    }
    Ok(0)
}

fn each_index(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    while index < array.len() {
        // The backing buffer stores at least one machine word per index,
        // so a valid index fits in a fixnum.
        block.run(&[Value::from_nonnegative_fixnum(index)])?;
        index = index.wrapping_add(1);
    }
    Ok(0)
}

fn reverse_each(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut remaining = array.len();
    while remaining != 0 {
        remaining = remaining.wrapping_sub(1);
        let Some(element) = array.get(remaining) else {
            break;
        };
        block.run(&[element])?;
        // A block can delete unread elements. Growth leaves the cursor alone.
        remaining = remaining.min(array.len());
    }
    Ok(0)
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_each(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(each(Array(array), &mut block), payload) }
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_each_index(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(each_index(Array(array), &mut block), payload) }
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_reverse_each(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(reverse_each(Array(array), &mut block), payload) }
}

fn drop_while(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    // The block can mutate the array, so read its current contents each time.
    while let Some(element) = array.get(index) {
        let result = block.run(&[element])?;
        if !result.is_truthy() {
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

fn map_in_place(array: Array, block: &mut Block) -> RubyResult<u64> {
    let mut index = 0;
    while let Some(element) = array.get(index) {
        let mapped = block.run(&[element])?;
        // The block can shrink or freeze the receiver before this store.
        array.store(block, index, mapped)?;
        index = index.wrapping_add(1);
    }
    Ok(0)
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_map_in_place(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(map_in_place(Array(array), &mut block), payload) }
}

fn filter(copy: Array, block: &mut Block, keep_truthy: bool) -> RubyResult<u64> {
    let mut read = 0;
    let mut write = 0;
    // Callbacks can mutate the receiver, but only this function sees the copy.
    while let Some(element) = copy.get(read) {
        if block.run(&[element])?.is_truthy() == keep_truthy {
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

fn filter_in_place(array: Array, block: &mut Block, keep_truthy: bool) -> RubyResult<u64> {
    let mut read = 0;
    let mut write = 0;
    let outcome: RubyResult<()> = (|| {
        while let Some(element) = array.get(read) {
            if block.run(&[element])?.is_truthy() == keep_truthy {
                if write != read {
                    array.store(block, write, element)?;
                }
                write = write.wrapping_add(1);
            }
            read = read.wrapping_add(1);
        }
        Ok(())
    })();

    let changed = write != read;
    if changed && write < array.len() {
        // Remove the gap while preserving the unread tail, even on an exit.
        // A failure here takes precedence over the pending block outcome.
        let _scope = match outcome {
            Err(RubyExit::Exception(exception)) => {
                Some(unsafe { ExceptionScope::enter(block.env, exception, true) })
            }
            _ => None,
        };
        let mut payload = 0;
        let status = unsafe {
            nat_rust_array_erase_range(
                block.env,
                array.0,
                write,
                read,
                block.native_exception,
                &mut payload,
            )
        };
        read_outcome(status, payload)?;
    }
    outcome.map(|()| u64::from(changed))
}

/// # Safety
///
/// The runtime must provide a live environment, block, and array, initialized
/// native exception storage, and writable storage for the returned payload.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_filter_in_place(
    env: *mut c_void,
    block: *mut c_void,
    native_exception: *mut c_void,
    array: *mut c_void,
    keep_truthy: bool,
    payload: *mut u64,
) -> Status {
    let mut block = unsafe { Block::new(env, block, native_exception) };
    unsafe { write_outcome(filter_in_place(Array(array), &mut block, keep_truthy), payload) }
}

fn compare(block: &mut Block, left: Value, right: Value) -> RubyResult<i64> {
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

fn minmax(array: Array, block: &mut Block) -> RubyResult<Value> {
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
        (Value::NIL, Value::NIL)
    };

    let mut payload = 0;
    let status = unsafe { nat_rust_array_pair(min, max, block.native_exception, &mut payload) };
    read_value_outcome(status, payload)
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
    unsafe { write_value_outcome(minmax(Array(array), &mut block), payload) }
}
