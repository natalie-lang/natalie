use crate::{nat_rust_visit_value, Status, Value};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;

extern "C" {
    fn realloc(address: *mut c_void, bytes: usize) -> *mut c_void;
    fn free(address: *mut c_void);
    fn abort() -> !;
    fn memcpy(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
    fn memmove(destination: *mut c_void, source: *const c_void, bytes: usize) -> *mut c_void;
}

// The C++ wrapper initializes the descriptor to zero and may move it with
// exclusive access. Only the first `size` slots are initialized and traced.
#[repr(C)]
pub(crate) struct ArrayStorage {
    size: usize,
    capacity: usize,
    data: *mut Value,
}

const MAX_CAPACITY: usize = (isize::MAX as usize) / size_of::<Value>();

fn byte_len(count: usize) -> usize {
    count.wrapping_mul(size_of::<Value>())
}

impl ArrayStorage {
    pub(crate) fn len(&self) -> usize {
        self.size
    }

    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        if index < self.size {
            Some(unsafe { self.get_unchecked(index) })
        } else {
            None
        }
    }

    // The caller must provide an index in the initialized prefix.
    pub(crate) unsafe fn get_unchecked(&self, index: usize) -> Value {
        unsafe { self.data.add(index).read() }
    }

    // The caller must provide an index in the initialized prefix.
    pub(crate) unsafe fn replace(&mut self, index: usize, value: Value) {
        unsafe { self.data.add(index).write(value) };
    }

    fn reserve(&mut self, capacity: usize) {
        if capacity <= self.capacity {
            return;
        }
        if capacity > MAX_CAPACITY {
            unsafe { abort() };
        }
        let bytes = byte_len(capacity);
        let data = unsafe { realloc(self.data.cast(), bytes) }.cast::<Value>();
        if data.is_null() {
            unsafe { abort() };
        }
        self.data = data;
        self.capacity = capacity;
    }

    fn grow(&mut self, required: usize) {
        if required > self.capacity {
            let doubled = self.capacity.wrapping_mul(2).min(MAX_CAPACITY);
            self.reserve(required.max(doubled));
        }
    }
}

/// # Safety
///
/// The descriptor and its initialized elements must stay live and unchanged
/// during visitation. The visitor and outcome slots must be valid.
#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_trace_array_storage(
    storage: *const ArrayStorage,
    visitor: *mut c_void,
    native_exception: *mut c_void,
    payload: *mut u64,
) -> Status {
    let storage = unsafe { &*storage };
    let mut index = 0;
    while index < storage.size {
        let value = unsafe { storage.data.add(index).read() };
        let status = unsafe { nat_rust_visit_value(visitor, value, native_exception, payload) };
        if !matches!(status, Status::Ok) {
            return status;
        }
        index = index.wrapping_add(1);
    }
    Status::Ok
}

// Each mutable descriptor must be live and exclusively accessible during
// the operation. The C++ wrapper establishes the index bounds and lifetime.

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_reserve(
    storage: *mut ArrayStorage,
    required: usize,
) {
    unsafe { &mut *storage }.grow(required);
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_copy_from(
    storage: *mut ArrayStorage,
    source: *const Value,
    count: usize,
) {
    let storage = unsafe { &mut *storage };
    storage.reserve(count);
    if count != 0 {
        // The source is a separate buffer with at least count live elements.
        unsafe { memcpy(storage.data.cast(), source.cast(), byte_len(count)) };
    }
    storage.size = count;
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_drop(storage: *mut ArrayStorage) {
    unsafe { free((*storage).data.cast()) };
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_resize(
    storage: *mut ArrayStorage,
    size: usize,
    filler: Value,
) {
    let storage = unsafe { &mut *storage };
    storage.reserve(size);
    let mut index = storage.size;
    while index < size {
        unsafe { storage.data.add(index).write(filler) };
        index = index.wrapping_add(1);
    }
    storage.size = size;
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_insert(
    storage: *mut ArrayStorage,
    index: usize,
    value: Value,
) {
    let storage = unsafe { &mut *storage };
    let size = storage.size;
    storage.grow(size.wrapping_add(1));
    unsafe {
        let slot = storage.data.add(index);
        if index != size {
            memmove(slot.add(1).cast(), slot.cast(), byte_len(size.wrapping_sub(index)));
        }
        slot.write(value);
    }
    storage.size = size.wrapping_add(1);
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_erase(
    storage: *mut ArrayStorage,
    start: usize,
    end: usize,
) {
    let storage = unsafe { &mut *storage };
    let end = end.min(storage.size);
    if start >= end {
        return;
    }
    let tail = storage.size.wrapping_sub(end);
    if tail != 0 {
        unsafe {
            memmove(storage.data.add(start).cast(), storage.data.add(end).cast(), byte_len(tail))
        };
    }
    storage.size = start.wrapping_add(tail);
}

#[no_mangle]
pub(crate) unsafe extern "C" fn nat_rust_array_storage_append(
    storage: *mut ArrayStorage,
    source: *const ArrayStorage,
    start: usize,
    count: usize,
) {
    let count = count.min(unsafe { (*source).size }.saturating_sub(start));
    if count == 0 {
        return;
    }
    let self_append = ptr::eq(storage, source);
    let storage = unsafe { &mut *storage };
    let size = storage.size;
    let new_size = size.wrapping_add(count);
    storage.grow(new_size);
    let source_data = if self_append {
        storage.data
    } else {
        unsafe { (*source).data }
    };
    // Even for self-append, the source ends before the appended range starts.
    unsafe {
        memcpy(storage.data.add(size).cast(), source_data.add(start).cast(), byte_len(count))
    };
    storage.size = new_size;
}
